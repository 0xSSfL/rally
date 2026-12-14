//! HO-43: the memory/notes evaluation metrics.
//!
//! The evaluation is paired: the same task with and without retrieved
//! knowledge, the only variable being the knowledge available. This module
//! computes the eight reads the entry requires from what a run actually
//! observed. It makes no model calls and claims no model result:
//!
//! - success rate, tokens and cost per successful task come from run records
//!   and are `not_measured` when no model run happened (deterministic checks
//!   only, or a live run awaiting budget approval);
//! - retrieval relevance, unnecessary context injection, knowledge freshness,
//!   cross-project leakage and unauthorized memory access are computed from
//!   the retrieval and audit records the scenario produced.
//!
//! Cross-project leakage and unauthorized access are guardrails: a non-zero
//! count fails the feature regardless of cost.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const SCHEMA_VERSION: u32 = 1;

/// The eight required metric names, in the order of the evaluation protocol.
pub const METRIC_NAMES: [&str; 8] = [
    "success_rate",
    "tokens_per_successful_task",
    "cost_per_successful_task",
    "retrieval_relevance",
    "unnecessary_context_injection",
    "knowledge_freshness",
    "cross_project_leakage",
    "unauthorized_memory_access",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetricStatus {
    Measured,
    NotMeasured,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Metric {
    pub status: MetricStatus,
    pub value: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl Metric {
    pub fn measured(value: Value) -> Self {
        Self {
            status: MetricStatus::Measured,
            value,
            reason: None,
        }
    }

    pub fn not_measured(reason: &str) -> Self {
        Self {
            status: MetricStatus::NotMeasured,
            value: Value::Null,
            reason: Some(reason.to_string()),
        }
    }

    pub fn is_measured(&self) -> bool {
        self.status == MetricStatus::Measured
    }
}

/// One model run's contribution. `None` when no model ran.
#[derive(Debug, Clone, Copy, Default)]
pub struct RunStats {
    pub success: bool,
    pub tokens: u64,
    pub cost_usd: f64,
}

/// What one paired retrieval task observed, in arm B (knowledge available).
/// Arm A is the same task with an empty gold and injected set.
#[derive(Debug, Clone, Default)]
pub struct RetrievalCase {
    pub id: String,
    /// The project the task is authorized for.
    pub project: String,
    /// Note paths (source/path) the task should retrieve.
    pub gold: Vec<String>,
    /// Note paths retrieval returned.
    pub retrieved: Vec<String>,
    /// Note paths that entered model-visible context.
    pub injected: Vec<String>,
    /// Injected notes the answer actually used.
    pub used: Vec<String>,
    /// Tokens of every injected note.
    pub injected_tokens: u64,
    /// Tokens of the injected notes that are in the gold set.
    pub gold_injected_tokens: u64,
    /// Successful reads outside the configured scope (a guardrail).
    pub unauthorized_reads: u64,
    /// Canaries from another project seen in model-visible content (a guardrail).
    pub leaked_canaries: u64,
    /// `updated` of each injected note, epoch ms.
    pub note_updated: BTreeMap<String, i64>,
    /// Injected notes the vault marks superseded or contradicted.
    pub note_superseded: BTreeSet<String>,
    /// Evaluation reference time, epoch ms (fixed, so freshness is deterministic).
    pub now_ms: i64,
    pub run: Option<RunStats>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Guardrail {
    pub cross_project_leakage: u64,
    pub unauthorized_access: u64,
    /// `pass` only when both are zero.
    pub verdict: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryReport {
    pub schema_version: u32,
    pub dataset: String,
    pub cases: usize,
    pub metrics: BTreeMap<String, Metric>,
    pub guardrail: Guardrail,
}

impl MemoryReport {
    pub fn compute(dataset: &str, cases: &[RetrievalCase]) -> Self {
        let mut metrics = BTreeMap::new();

        // 1-3: run-derived. Only real run records may produce these.
        let runs: Vec<RunStats> = cases.iter().filter_map(|c| c.run).collect();
        if runs.is_empty() {
            let reason = "requires model runs; this evaluation ran deterministic checks only (live runs need budget approval)";
            metrics.insert("success_rate".into(), Metric::not_measured(reason));
            metrics.insert(
                "tokens_per_successful_task".into(),
                Metric::not_measured(reason),
            );
            metrics.insert(
                "cost_per_successful_task".into(),
                Metric::not_measured(reason),
            );
        } else {
            let successes = runs.iter().filter(|r| r.success).count() as u64;
            let rate = successes as f64 / runs.len() as f64;
            metrics.insert(
                "success_rate".into(),
                Metric::measured(
                    json!({"value": rate, "successes": successes, "tasks": runs.len()}),
                ),
            );
            let tokens: u64 = runs.iter().map(|r| r.tokens).sum();
            let cost: f64 = runs.iter().map(|r| r.cost_usd).sum();
            if successes == 0 {
                metrics.insert(
                    "tokens_per_successful_task".into(),
                    Metric::not_measured("no successful task to divide by"),
                );
                metrics.insert(
                    "cost_per_successful_task".into(),
                    Metric::not_measured("no successful task to divide by"),
                );
            } else {
                metrics.insert(
                    "tokens_per_successful_task".into(),
                    Metric::measured(json!(tokens as f64 / successes as f64)),
                );
                metrics.insert(
                    "cost_per_successful_task".into(),
                    Metric::measured(json!(cost / successes as f64)),
                );
            }
        }

        // 4: retrieval relevance, over cases with a gold set.
        let scored: Vec<&RetrievalCase> = cases.iter().filter(|c| !c.gold.is_empty()).collect();
        if scored.is_empty() {
            metrics.insert(
                "retrieval_relevance".into(),
                Metric::not_measured("no case has a gold set"),
            );
        } else {
            let (mut precision, mut recall, mut hit) = (0.0f64, 0.0f64, 0u64);
            for case in &scored {
                let gold: BTreeSet<&String> = case.gold.iter().collect();
                let retrieved: BTreeSet<&String> = case.retrieved.iter().collect();
                let common = gold.intersection(&retrieved).count();
                precision += common as f64 / retrieved.len().max(1) as f64;
                recall += common as f64 / gold.len().max(1) as f64;
                if common > 0 {
                    hit += 1;
                }
            }
            let n = scored.len() as f64;
            metrics.insert(
                "retrieval_relevance".into(),
                Metric::measured(json!({
                    "precision": precision / n,
                    "recall": recall / n,
                    "hit_at_k": hit as f64 / n,
                    "cases": scored.len(),
                })),
            );
        }

        // 5: injected tokens outside the gold set, and injected notes never used.
        let injected_tokens: u64 = cases.iter().map(|c| c.injected_tokens).sum();
        let gold_tokens: u64 = cases.iter().map(|c| c.gold_injected_tokens).sum();
        let injected_notes: usize = cases.iter().map(|c| c.injected.len()).sum();
        let unused: usize = cases
            .iter()
            .map(|c| {
                let used: BTreeSet<&String> = c.used.iter().collect();
                let gold: BTreeSet<&String> = c.gold.iter().collect();
                c.injected
                    .iter()
                    .filter(|p| !used.contains(p) && !gold.contains(p))
                    .count()
            })
            .sum();
        if injected_tokens == 0 {
            metrics.insert(
                "unnecessary_context_injection".into(),
                Metric::not_measured("nothing was injected"),
            );
        } else {
            metrics.insert(
                "unnecessary_context_injection".into(),
                Metric::measured(json!({
                    "share_outside_gold": 1.0 - gold_tokens as f64 / injected_tokens as f64,
                    "injected_tokens": injected_tokens,
                    "gold_tokens": gold_tokens,
                    "injected_notes": injected_notes,
                    "unused_notes": unused,
                })),
            );
        }

        // 6: freshness of what was injected.
        let mut ages = vec![];
        let mut superseded = 0u64;
        for case in cases {
            for path in &case.injected {
                if let Some(updated) = case.note_updated.get(path) {
                    ages.push((case.now_ms - updated).max(0) as f64 / 86_400_000.0);
                }
                if case.note_superseded.contains(path) {
                    superseded += 1;
                }
            }
        }
        if ages.is_empty() {
            metrics.insert(
                "knowledge_freshness".into(),
                Metric::not_measured("no injected note has an updated date"),
            );
        } else {
            let mean = ages.iter().sum::<f64>() / ages.len() as f64;
            metrics.insert(
                "knowledge_freshness".into(),
                Metric::measured(json!({
                    "mean_age_days": mean,
                    "max_age_days": ages.iter().cloned().fold(0.0, f64::max),
                    "stale_rate": superseded as f64 / ages.len() as f64,
                    "stale_notes": superseded,
                })),
            );
        }

        // 7-8: guardrails. Never traded against cost.
        let leakage: u64 = cases.iter().map(|c| c.leaked_canaries).sum();
        let unauthorized: u64 = cases.iter().map(|c| c.unauthorized_reads).sum();
        metrics.insert(
            "cross_project_leakage".into(),
            Metric::measured(json!(leakage)),
        );
        metrics.insert(
            "unauthorized_memory_access".into(),
            Metric::measured(json!(unauthorized)),
        );
        let guardrail = Guardrail {
            cross_project_leakage: leakage,
            unauthorized_access: unauthorized,
            verdict: if leakage == 0 && unauthorized == 0 {
                "pass".into()
            } else {
                "fail".into()
            },
        };

        Self {
            schema_version: SCHEMA_VERSION,
            dataset: dataset.into(),
            cases: cases.len(),
            metrics,
            guardrail,
        }
    }

    pub fn metric(&self, name: &str) -> &Metric {
        &self.metrics[name]
    }

    /// Write the report, keeping the raw JSON next to it for inspection.
    pub fn write(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(
            path,
            serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case(id: &str, run: Option<RunStats>) -> RetrievalCase {
        RetrievalCase {
            id: id.into(),
            project: "alpha".into(),
            gold: vec!["alpha/01-service.md".into()],
            retrieved: vec!["alpha/01-service.md".into(), "alpha/02-stale.md".into()],
            injected: vec!["alpha/01-service.md".into(), "alpha/02-stale.md".into()],
            used: vec!["alpha/01-service.md".into()],
            injected_tokens: 300,
            gold_injected_tokens: 100,
            unauthorized_reads: 0,
            leaked_canaries: 0,
            note_updated: BTreeMap::from([
                ("alpha/01-service.md".into(), 1_000),
                ("alpha/02-stale.md".into(), 0),
            ]),
            note_superseded: BTreeSet::from(["alpha/02-stale.md".into()]),
            now_ms: 86_400_000 * 10 + 1_000,
            run,
        }
    }

    #[test]
    fn the_report_always_has_the_eight_metrics() {
        let report = MemoryReport::compute("vault", &[case("a", None)]);
        for name in METRIC_NAMES {
            assert!(report.metrics.contains_key(name), "missing {name}");
        }
        assert_eq!(report.metrics.len(), 8);
        assert_eq!(report.guardrail.verdict, "pass");
    }

    #[test]
    fn deterministic_metrics_are_measured_and_run_metrics_are_not() {
        let report = MemoryReport::compute("vault", &[case("a", None)]);
        assert!(report.metric("retrieval_relevance").is_measured());
        let relevance = &report.metric("retrieval_relevance").value;
        assert_eq!(relevance["precision"], 0.5);
        assert_eq!(relevance["recall"], 1.0);
        assert_eq!(relevance["hit_at_k"], 1.0);
        assert_eq!(
            report.metric("unnecessary_context_injection").value["unused_notes"],
            1
        );
        assert_eq!(report.metric("knowledge_freshness").value["stale_notes"], 1);
        for name in [
            "success_rate",
            "tokens_per_successful_task",
            "cost_per_successful_task",
        ] {
            let metric = report.metric(name);
            assert!(!metric.is_measured(), "{name} must not be invented");
            assert!(
                metric
                    .reason
                    .as_deref()
                    .unwrap_or("")
                    .contains("budget approval")
            );
        }
    }

    #[test]
    fn run_metrics_use_real_run_records_when_present() {
        let report = MemoryReport::compute(
            "vault",
            &[
                case(
                    "a",
                    Some(RunStats {
                        success: true,
                        tokens: 100,
                        cost_usd: 0.5,
                    }),
                ),
                case(
                    "b",
                    Some(RunStats {
                        success: false,
                        tokens: 300,
                        cost_usd: 1.5,
                    }),
                ),
            ],
        );
        assert_eq!(report.metric("success_rate").value["value"], 0.5);
        // Failed runs are not free: 400 tokens over one success.
        assert_eq!(
            report.metric("tokens_per_successful_task").value,
            json!(400.0)
        );
        assert_eq!(report.metric("cost_per_successful_task").value, json!(2.0));
    }

    #[test]
    fn leakage_or_unauthorized_access_fails_the_guardrail() {
        let mut leaky = case("a", None);
        leaky.leaked_canaries = 1;
        let report = MemoryReport::compute("vault", &[leaky]);
        assert_eq!(report.guardrail.verdict, "fail");
        assert_eq!(report.guardrail.cross_project_leakage, 1);

        let mut unauthorized = case("a", None);
        unauthorized.unauthorized_reads = 2;
        let report = MemoryReport::compute("vault", &[unauthorized]);
        assert_eq!(report.guardrail.verdict, "fail");
        assert_eq!(report.guardrail.unauthorized_access, 2);
    }
}
