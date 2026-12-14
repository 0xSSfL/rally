//! Accounting over rally's own records.
//!
//! Two sources, both produced by rally itself:
//!
//! 1. `rally run --format json` prints one JSON object per event. A
//!    `step_finish` event carries the step's `tokens` and `cost`; `tool_use`
//!    events name the tools; `retry` events count provider retries.
//! 2. `rally usage --json` aggregates the isolated session database.
//!
//! The framework parses them and reconciles one against the other. It never
//! invents a third source and never fills a missing number with a guess.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::result::{Reconciliation, TokenCounts};

#[derive(Debug, Clone)]
pub struct StepUsage {
    pub tokens: TokenCounts,
    pub cost: Option<f64>,
}

/// One `rally run --format json` invocation, parsed.
#[derive(Debug, Clone, Default)]
pub struct ParsedRun {
    pub events: usize,
    pub malformed_lines: usize,
    pub session_ids: BTreeSet<String>,
    pub steps: Vec<StepUsage>,
    pub tool_calls: BTreeMap<String, u64>,
    pub tool_errors: u64,
    pub retries: u64,
    pub errors: Vec<String>,
}

impl ParsedRun {
    pub fn merge(&mut self, other: ParsedRun) {
        self.events += other.events;
        self.malformed_lines += other.malformed_lines;
        self.session_ids.extend(other.session_ids);
        self.steps.extend(other.steps);
        for (tool, count) in other.tool_calls {
            *self.tool_calls.entry(tool).or_default() += count;
        }
        self.tool_errors += other.tool_errors;
        self.retries += other.retries;
        self.errors.extend(other.errors);
    }
}

fn number(value: Option<&Value>) -> u64 {
    value.and_then(Value::as_u64).unwrap_or(0)
}

fn parse_tokens(value: &Value) -> TokenCounts {
    TokenCounts {
        input: number(value.get("input")),
        output: number(value.get("output")),
        reasoning: number(value.get("reasoning")),
        cache_read: number(value.pointer("/cache/read")),
        cache_write: number(value.pointer("/cache/write")),
    }
}

/// Parse the JSONL printed by `rally run --format json`. Non-JSON lines are
/// counted, not fatal: a crash may leave a partial line.
pub fn parse_jsonl(stdout: &str) -> ParsedRun {
    let mut out = ParsedRun::default();
    for line in stdout.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            out.malformed_lines += 1;
            continue;
        };
        out.events += 1;
        if let Some(session) = event.get("sessionID").and_then(Value::as_str) {
            out.session_ids.insert(session.to_string());
        }
        match event.get("type").and_then(Value::as_str).unwrap_or("") {
            "step_finish" => {
                let part = &event["part"];
                if let Some(tokens) = part.get("tokens").filter(|t| !t.is_null()) {
                    out.steps.push(StepUsage {
                        tokens: parse_tokens(tokens),
                        cost: part.get("cost").and_then(Value::as_f64),
                    });
                }
            }
            "tool_use" => {
                let part = &event["part"];
                let tool = part
                    .get("tool")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_string();
                *out.tool_calls.entry(tool).or_default() += 1;
                if part.pointer("/state/status").and_then(Value::as_str) == Some("error") {
                    out.tool_errors += 1;
                }
            }
            "retry" => out.retries += 1,
            "error" => {
                let message = event
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or("provider error");
                out.errors.push(message.to_string());
            }
            _ => {}
        }
    }
    out
}

/// Token and cost totals derived from step events, with the prefix/accumulated
/// split.
#[derive(Debug, Clone, Default)]
pub struct UsageAggregate {
    pub requests: u64,
    pub tokens: TokenCounts,
    pub cost: Option<f64>,
    pub prefix_prompt_tokens: Option<u64>,
    pub accumulated_prompt_tokens: Option<u64>,
    pub split_source: String,
    pub missing: Vec<String>,
}

/// `prefix` is the first request's prompt (system, instructions, tool
/// definitions, task). `accumulated` is the context re-sent after it: for each
/// later request, its prompt minus the prefix, floored at zero. The derivation
/// is recorded in `split_source`; it is not a provider-reported number.
pub fn aggregate(steps: &[StepUsage]) -> UsageAggregate {
    if steps.is_empty() {
        return UsageAggregate {
            split_source: "unavailable: no step_finish events".into(),
            missing: vec![
                "tokens".into(),
                "prefix_prompt_tokens".into(),
                "accumulated_prompt_tokens".into(),
            ],
            ..Default::default()
        };
    }
    let mut tokens = TokenCounts::default();
    let mut cost = 0.0;
    let mut missing_cost = false;
    for step in steps {
        tokens.add(&step.tokens);
        match step.cost {
            Some(c) => cost += c,
            None => missing_cost = true,
        }
    }
    let prefix = steps[0].tokens.prompt();
    let accumulated: u64 = steps[1..]
        .iter()
        .map(|s| s.tokens.prompt().saturating_sub(prefix))
        .sum();
    UsageAggregate {
        requests: steps.len() as u64,
        tokens,
        // A partial sum would read as the whole spend: leave it unknown and
        // name it instead.
        cost: if missing_cost { None } else { Some(cost) },
        prefix_prompt_tokens: Some(prefix),
        accumulated_prompt_tokens: Some(accumulated),
        split_source: "derived: prefix = prompt of the first request; accumulated = sum over later requests of max(0, prompt - prefix)".into(),
        missing: if missing_cost { vec!["cost".into()] } else { vec![] },
    }
}

/// The `tokens` object of `rally usage --json` (`TokenTotals`).
pub fn usage_report_tokens(report: &Value) -> Option<TokenCounts> {
    let tokens = report.get("tokens")?;
    // `TokenTotals` serializes camelCase (`cacheRead`/`cacheWrite`); accept the snake_case form too so a
    // report written by another version still parses, but never read a missing field as zero silently.
    let field = |snake: &str, camel: &str| number(tokens.get(snake).or_else(|| tokens.get(camel)));
    Some(TokenCounts {
        input: number(tokens.get("input")),
        output: number(tokens.get("output")),
        reasoning: number(tokens.get("reasoning")),
        cache_read: field("cache_read", "cacheRead"),
        cache_write: field("cache_write", "cacheWrite"),
    })
}

pub fn usage_report_cost(report: &Value) -> Option<f64> {
    report.get("cost").and_then(Value::as_f64)
}

/// Compare the JSONL totals with the database aggregate attributable to this
/// run: `after` minus `before` (`rally usage --json` snapshots). A non-zero
/// delta is kept and explained, never reconciled away.
pub fn reconcile(
    aggregate: &UsageAggregate,
    before: Option<&Value>,
    after: Option<&Value>,
) -> Reconciliation {
    let jsonl = (aggregate.requests > 0).then_some(aggregate.tokens.clone());
    let report_tokens = after.and_then(usage_report_tokens).map(|after| {
        let before = before.and_then(usage_report_tokens).unwrap_or_default();
        after.sub(&before)
    });
    let cost_jsonl = aggregate.cost;
    let cost_report = match (
        after.and_then(usage_report_cost),
        before.and_then(usage_report_cost),
    ) {
        (Some(after), Some(before)) => Some(after - before),
        (Some(after), None) => Some(after),
        _ => None,
    };
    let cost_partial = jsonl.is_some() && (cost_jsonl.is_none() || cost_report.is_none());
    if after.is_none() || jsonl.is_none() {
        return Reconciliation {
            status: "unavailable".into(),
            jsonl,
            report: report_tokens,
            delta: None,
            cost_jsonl,
            cost_report,
            cost_delta: None,
            cost_partial,
            note: "no usage report or no step events; nothing to reconcile".into(),
        };
    }
    let jsonl_tokens = jsonl.clone().unwrap_or_default();
    let report_tokens = report_tokens.unwrap_or_default();
    let delta = jsonl_tokens.sub(&report_tokens);
    let cost_delta = match (cost_jsonl, cost_report) {
        (Some(a), Some(b)) => Some(a - b),
        _ => None,
    };
    let tokens_equal = delta.is_zero();
    let cost_equal = cost_delta.is_none_or(|d| d.abs() < 1e-9);
    let no_baseline = before.is_none();
    let (status, note) = if no_baseline {
        (
            "partial".to_string(),
            "no pre-run usage snapshot: the report may include earlier sessions in the isolated database".to_string(),
        )
    } else if tokens_equal && cost_equal {
        (
            "exact".to_string(),
            if cost_partial {
                "token totals agree; cost is partial because a step recorded none".to_string()
            } else {
                "the step events and the provider report agree".to_string()
            },
        )
    } else if report_tokens.is_zero() && !jsonl_tokens.is_zero() {
        (
            "partial".to_string(),
            "the provider report is empty while step events recorded usage; the report cannot attribute it".to_string(),
        )
    } else {
        (
            "mismatch".to_string(),
            "the provider report omits auxiliary UsageRecorded spend (title, compaction, warming); the delta is recorded, not reconciled away".to_string(),
        )
    };
    Reconciliation {
        status,
        jsonl: Some(jsonl_tokens),
        report: Some(report_tokens),
        delta: Some(delta),
        cost_jsonl,
        cost_report,
        cost_delta,
        cost_partial,
        note,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jsonl() -> String {
        [
            r#"{"type":"step_start","sessionID":"s1","part":{"type":"step-start"}}"#,
            r#"{"type":"tool_use","sessionID":"s1","part":{"tool":"read","state":{"status":"completed"}}}"#,
            r#"{"type":"tool_use","sessionID":"s1","part":{"tool":"read","state":{"status":"completed"}}}"#,
            r#"{"type":"tool_use","sessionID":"s1","part":{"tool":"write","state":{"status":"error"}}}"#,
            r#"{"type":"retry","sessionID":"s1","attempt":1}"#,
            r#"{"type":"step_finish","sessionID":"s1","part":{"tokens":{"input":100,"output":10,"reasoning":2,"cache":{"read":50,"write":5}},"cost":0.5}}"#,
            r#"{"type":"step_finish","sessionID":"s1","part":{"tokens":{"input":200,"output":20,"reasoning":4,"cache":{"read":100,"write":10}},"cost":0.75}}"#,
            r#"{"type":"error","sessionID":"s1","error":{"message":"boom"}}"#,
            "not json",
        ]
        .join("\n")
    }

    #[test]
    fn parses_steps_tools_retries_and_errors() {
        let parsed = parse_jsonl(&jsonl());
        assert_eq!(parsed.events, 8);
        assert_eq!(parsed.malformed_lines, 1);
        assert_eq!(parsed.steps.len(), 2);
        assert_eq!(parsed.tool_calls.get("read"), Some(&2));
        assert_eq!(parsed.tool_calls.get("write"), Some(&1));
        assert_eq!(parsed.tool_errors, 1);
        assert_eq!(parsed.retries, 1);
        assert_eq!(parsed.errors, vec!["boom".to_string()]);
        assert!(parsed.session_ids.contains("s1"));
    }

    #[test]
    fn splits_prefix_from_accumulated_context() {
        let parsed = parse_jsonl(&jsonl());
        let agg = aggregate(&parsed.steps);
        // First prompt: 100 input + 50 cache read + 5 cache write.
        assert_eq!(agg.prefix_prompt_tokens, Some(155));
        // Second prompt: 200 + 100 + 10 = 310; 310 - 155 = 155 accumulated.
        assert_eq!(agg.accumulated_prompt_tokens, Some(155));
        assert_eq!(agg.requests, 2);
        assert_eq!(agg.tokens.output, 30);
        assert_eq!(agg.tokens.reasoning, 6);
        assert_eq!(agg.cost, Some(1.25));
    }

    #[test]
    fn empty_steps_are_named_as_missing() {
        let agg = aggregate(&[]);
        assert!(agg.missing.contains(&"prefix_prompt_tokens".to_string()));
        assert_eq!(agg.split_source, "unavailable: no step_finish events");
    }

    #[test]
    fn reconciles_exactly_and_reports_mismatches() {
        let parsed = parse_jsonl(&jsonl());
        let agg = aggregate(&parsed.steps);
        let exact = serde_json::json!({
            "tokens": {"input": 300, "output": 30, "reasoning": 6, "cache_read": 150, "cache_write": 15},
            "cost": 1.25
        });
        let empty = serde_json::json!({"tokens": {}, "cost": 0.0});
        let r = reconcile(&agg, Some(&empty), Some(&exact));
        assert_eq!(r.status, "exact", "{r:?}");
        // Without a pre-run snapshot the report may include earlier sessions.
        let r = reconcile(&agg, None, Some(&exact));
        assert_eq!(r.status, "partial", "{r:?}");

        let short = serde_json::json!({
            "tokens": {"input": 300, "output": 20, "reasoning": 6, "cache_read": 150, "cache_write": 15},
            "cost": 1.0
        });
        let r = reconcile(&agg, Some(&empty), Some(&short));
        assert_eq!(r.status, "mismatch");
        assert_eq!(r.delta.as_ref().unwrap().output, 10);
        assert!((r.cost_delta.unwrap() - 0.25).abs() < 1e-9);
        assert!(r.note.contains("auxiliary"));

        let r = reconcile(&agg, None, None);
        assert_eq!(r.status, "unavailable");
    }

    #[test]
    fn usage_report_cache_fields_are_read_from_camel_case() {
        // `rally usage --json` serializes `TokenTotals` as camelCase; reading `cache_read` alone silently
        // reported zero cache activity and made every run with a cache hit look like a mismatch.
        let report = serde_json::json!({
            "tokens": {"input": 300, "output": 20, "reasoning": 6, "cacheRead": 150, "cacheWrite": 15},
            "cost": 1.0
        });
        let t = usage_report_tokens(&report).expect("tokens");
        assert_eq!((t.cache_read, t.cache_write), (150, 15));
        // The snake_case form is still accepted for reports from another version.
        let legacy = serde_json::json!({"tokens": {"cache_read": 7, "cache_write": 3}});
        let t = usage_report_tokens(&legacy).expect("tokens");
        assert_eq!((t.cache_read, t.cache_write), (7, 3));
    }

    #[test]
    fn reconciliation_uses_only_the_run_delta() {        let parsed = parse_jsonl(&jsonl());
        let agg = aggregate(&parsed.steps);
        let before = serde_json::json!({"tokens": {"input": 1000}, "cost": 5.0});
        let after = serde_json::json!({"tokens": {"input": 1300, "output": 30, "reasoning": 6, "cache_read": 150, "cache_write": 15}, "cost": 6.25});
        let r = reconcile(&agg, Some(&before), Some(&after));
        assert_eq!(r.status, "exact", "{r:?}");
        assert_eq!(r.report.as_ref().unwrap().input, 300);
        assert_eq!(r.cost_report, Some(1.25));
    }

    #[test]
    fn a_missing_step_cost_is_flagged_not_summed() {
        let steps = vec![
            StepUsage {
                tokens: TokenCounts {
                    input: 10,
                    ..Default::default()
                },
                cost: Some(0.5),
            },
            StepUsage {
                tokens: TokenCounts {
                    input: 10,
                    ..Default::default()
                },
                cost: None,
            },
        ];
        let agg = aggregate(&steps);
        assert_eq!(agg.cost, None);
        assert!(agg.missing.contains(&"cost".to_string()));
        let r = reconcile(
            &agg,
            None,
            Some(&serde_json::json!({"tokens": {"input": 20}, "cost": 0.5})),
        );
        assert!(r.cost_partial);
    }
}
