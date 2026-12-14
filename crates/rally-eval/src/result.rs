//! The result report: one JSON document per run, with the identity of the
//! model, the rally build, the dataset and the adapter.
//!
//! The report refuses to be written without those four pieces of identity.
//! A missing measurement field is written as `null` and named in
//! `usage.missing`, never guessed.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::manifest::Expected;
use crate::pricing::{PriceProvenance, PricingBasis, RouteKind};

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunMode {
    DryRun,
    Mocked,
    Live,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskOutcome {
    /// The independent verifier passed.
    Pass,
    /// The verifier ran and failed.
    Fail,
    /// The framework or the rally invocation failed before a verdict existed.
    Error,
    Timeout,
    Interrupted,
    /// Not run in this mode (or stopped by a budget).
    Skipped,
}

impl TaskOutcome {
    pub fn as_str(&self) -> &'static str {
        match self {
            TaskOutcome::Pass => "pass",
            TaskOutcome::Fail => "fail",
            TaskOutcome::Error => "error",
            TaskOutcome::Timeout => "timeout",
            TaskOutcome::Interrupted => "interrupted",
            TaskOutcome::Skipped => "skipped",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenCounts {
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl TokenCounts {
    /// Everything the provider was asked to read: non-cached input plus both
    /// cache directions.
    pub fn prompt(&self) -> u64 {
        self.input + self.cache_read + self.cache_write
    }

    pub fn total(&self) -> u64 {
        self.prompt() + self.output + self.reasoning
    }

    pub fn add(&mut self, other: &TokenCounts) {
        self.input += other.input;
        self.output += other.output;
        self.reasoning += other.reasoning;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
    }

    pub fn sub(&self, other: &TokenCounts) -> TokenCounts {
        TokenCounts {
            input: self.input.saturating_sub(other.input),
            output: self.output.saturating_sub(other.output),
            reasoning: self.reasoning.saturating_sub(other.reasoning),
            cache_read: self.cache_read.saturating_sub(other.cache_read),
            cache_write: self.cache_write.saturating_sub(other.cache_write),
        }
    }

    pub fn is_zero(&self) -> bool {
        *self == TokenCounts::default()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdapterIdentity {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RallyIdentity {
    pub binary: String,
    pub binary_sha256: String,
    pub version_line: String,
    /// HEAD of the checkout the binary was built from. The binary itself is
    /// identified by `binary_sha256`; a binary can outlive its checkout.
    pub checkout_commit: String,
    pub dirty: bool,
    pub repo: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatasetIdentity {
    pub name: String,
    pub version: String,
    pub manifest: String,
    pub manifest_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelIdentity {
    pub provider_id: String,
    pub model_id: String,
    pub variant: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolPermissionsRecord {
    pub auto: bool,
    pub agent: Option<String>,
    /// What the fixture expected to be used. Informational: rally's own
    /// permission rules decide what actually runs, and the tool calls are
    /// recorded separately.
    pub expected_tools: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigFileRecord {
    /// Relative to the isolated config root.
    pub path: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextConfiguration {
    pub model_pin: String,
    pub model_context_limit: u64,
    pub model_output_limit: u64,
    /// Config files by hash only: contents may hold credentials in live mode.
    pub config_files: Vec<ConfigFileRecord>,
    /// Names of the environment variables the runner sets. Values are never recorded.
    pub env_names: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionRecord {
    pub non_interactive: bool,
    pub standalone: bool,
    pub argv_template: Vec<String>,
    pub working_directory: String,
    pub concurrency: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunIdentity {
    pub run_id: String,
    pub started_at: String,
    pub finished_at: String,
    pub mode: RunMode,
    pub adapter: AdapterIdentity,
    pub rally: RallyIdentity,
    pub dataset: DatasetIdentity,
    pub model: ModelIdentity,
    pub model_parameters: Value,
    pub tool_permissions: ToolPermissionsRecord,
    pub context_configuration: ContextConfiguration,
    pub execution: ExecutionRecord,
    pub budget: Value,
    pub notes: Vec<String>,
}

impl RunIdentity {
    /// Fields the report refuses to omit. An empty vector means it may be written.
    pub fn missing_required(&self) -> Vec<String> {
        let mut missing = vec![];
        let mut require = |field: &str, value: &str| {
            if value.trim().is_empty() || value == "unknown" {
                missing.push(field.to_string());
            }
        };
        require("adapter.name", &self.adapter.name);
        require("adapter.version", &self.adapter.version);
        require("rally.checkout_commit", &self.rally.checkout_commit);
        require("rally.binary_sha256", &self.rally.binary_sha256);
        require("dataset.name", &self.dataset.name);
        require("dataset.version", &self.dataset.version);
        require("model.provider_id", &self.model.provider_id);
        require("model.model_id", &self.model.model_id);
        missing
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InvocationSpec {
    pub message: String,
    pub message_sha256: String,
    pub extra_args: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskSpecRecord {
    pub text: String,
    pub text_sha256: String,
    pub category: String,
    pub fixture: String,
    pub fixture_sha256: String,
    pub verify: String,
    pub expected: Expected,
    pub timeout_s: u64,
    pub invocations: Vec<InvocationSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceRecord {
    pub source_fixture: String,
    pub files: usize,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InvocationRecord {
    pub index: usize,
    pub argv: Vec<String>,
    pub exit: Option<i32>,
    pub signal: Option<i32>,
    pub timed_out: bool,
    pub duration_ms: u64,
    pub stdout_sha256: String,
    pub stdout_bytes: usize,
    pub stderr_bytes: usize,
    pub stderr_tail: String,
    pub json_events: usize,
    pub session_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reconciliation {
    /// `exact`, `partial`, `mismatch` or `unavailable`.
    pub status: String,
    pub jsonl: Option<TokenCounts>,
    pub report: Option<TokenCounts>,
    pub delta: Option<TokenCounts>,
    pub cost_jsonl: Option<f64>,
    pub cost_report: Option<f64>,
    pub cost_delta: Option<f64>,
    /// True when at least one step had no cost, so the cost totals are partial.
    pub cost_partial: bool,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageRecord {
    pub source: String,
    pub requests: u64,
    pub tokens: TokenCounts,
    /// Prompt tokens of the first request: system, instructions, tool
    /// definitions and the task.
    pub prefix_prompt_tokens: Option<u64>,
    /// Re-sent context after the prefix: sum over requests of
    /// max(0, prompt_i - prefix). Zero when not derivable.
    pub accumulated_prompt_tokens: Option<u64>,
    pub split_source: String,
    /// `rally usage --json` taken before the run: its aggregate covers the
    /// whole isolated database, so only the after-minus-before delta is
    /// attributable to this run.
    pub usage_report_baseline: Option<Value>,
    /// `rally usage --json` taken after the run, aggregate only (no messages).
    pub usage_report: Option<Value>,
    pub reconciliation: Reconciliation,
    /// Named fields that could not be derived, never guessed.
    pub missing: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostKind {
    /// rally recorded a cost for this run. That number is what rally attached
    /// to its step events (the provider's reported cost when there was one,
    /// else its catalog price); it is not an independently verified invoice.
    ActualCharge,
    /// The manifest's list prices applied to measured tokens: an estimate,
    /// never the bill.
    ApiEquivalentEstimate,
    /// No trustworthy cost number: no price list, or a token class with no
    /// declared price. Unknown is not zero.
    Unknown,
}

impl CostKind {
    /// A subscription route never bills per token: there, a recorded catalog
    /// number is not a charge, so the only honest label is the estimate (when
    /// one exists) or unknown. Elsewhere a recorded cost is the strongest
    /// statement, then an estimate, then nothing.
    ///
    /// `api_equivalent_estimate` means "a list-price estimate, not a charge";
    /// the basis field says whether the list was API-equivalent or the
    /// provider's own tariff.
    pub fn classify(
        recorded_usd: Option<f64>,
        estimated_usd: Option<f64>,
        route: RouteKind,
    ) -> CostKind {
        if route == RouteKind::Subscription {
            return if estimated_usd.is_some() {
                CostKind::ApiEquivalentEstimate
            } else {
                CostKind::Unknown
            };
        }
        // A recorded number on a route that is not known to bill per token cannot be called a charge:
        // it may be the catalog's own figure or a zero the provider reported on a subscription.
        if route == RouteKind::Unknown {
            return if estimated_usd.is_some() {
                CostKind::ApiEquivalentEstimate
            } else if recorded_usd.is_some() {
                CostKind::Unknown
            } else {
                CostKind::Unknown
            };
        }
        if recorded_usd.is_some() {
            return CostKind::ActualCharge;
        }
        if estimated_usd.is_some() {
            return CostKind::ApiEquivalentEstimate;
        }
        CostKind::Unknown
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CostRecord {
    /// Sum of the cost rally itself recorded on step events. This is a charge
    /// only in the sense above; it is kept separate from the estimate.
    pub rally_recorded_usd: Option<f64>,
    /// The framework's own estimate from the manifest price list. Not a
    /// substitute for the recorded value and never presented as the bill.
    pub estimated_api_equivalent_usd: Option<f64>,
    /// Where the price list came from and what it describes.
    pub pricing_provenance: Option<PriceProvenance>,
    /// `api_equivalent` or `provider_charged`; `null` when the manifest
    /// declares no price list.
    pub pricing_basis: Option<PricingBasis>,
    /// The route detected from the local configuration for this run.
    pub resolved_route: RouteKind,
    /// Whether the numbers above are a charge, an API-equivalent estimate or
    /// nothing trustworthy.
    pub cost_kind: CostKind,
    /// Why the estimate is unknown, when it is.
    pub estimate_unknown_reason: Option<String>,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCallCount {
    pub tool: String,
    pub count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerificationRecord {
    pub command: Vec<String>,
    pub exit: Option<i32>,
    /// `pass` or `fail`: the verifier's own verdict, independent of the agent.
    pub verdict: String,
    pub expected: Expected,
    pub matched_expected: bool,
    pub duration_ms: u64,
    pub stdout_tail: String,
    pub stderr_tail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskResult {
    pub id: String,
    pub category: String,
    pub result: TaskOutcome,
    pub expected: Expected,
    pub matched_expected: bool,
    pub task_spec: TaskSpecRecord,
    pub workspace: WorkspaceRecord,
    pub invocations: Vec<InvocationRecord>,
    pub usage: UsageRecord,
    pub cost: CostRecord,
    pub tool_calls: Vec<ToolCallCount>,
    pub verification: VerificationRecord,
    /// Why the task did not produce a clean verdict, if it did not.
    pub failure: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Summary {
    pub tasks_total: usize,
    pub tasks_run: usize,
    pub tasks_skipped: usize,
    pub matched_expected: usize,
    pub unmatched_expected: usize,
    pub errors: usize,
    pub total_tokens: u64,
    /// Sum over tasks that recorded a cost. Read `cost_missing_tasks` to know
    /// whether this is the whole spend or only the attributable part.
    pub total_cost_usd: f64,
    /// Tasks whose cost could not be attributed (recorded as `null`).
    pub cost_missing_tasks: usize,
}

/// One task's contribution to the summary, so the accounting rule can be
/// tested without building a whole `TaskResult`.
#[derive(Debug, Clone)]
pub struct SummaryRow {
    pub outcome: TaskOutcome,
    pub matched_expected: bool,
    pub tokens: u64,
    pub cost_usd: Option<f64>,
}

impl Summary {
    /// Skipped tasks are not run and not billed. Every other outcome counts,
    /// including failures: dropping them is the easiest way to fake a result.
    pub fn from_rows(rows: &[SummaryRow]) -> Summary {
        let mut s = Summary {
            tasks_total: rows.len(),
            tasks_run: 0,
            tasks_skipped: 0,
            matched_expected: 0,
            unmatched_expected: 0,
            errors: 0,
            total_tokens: 0,
            total_cost_usd: 0.0,
            cost_missing_tasks: 0,
        };
        for row in rows {
            if row.outcome == TaskOutcome::Skipped {
                s.tasks_skipped += 1;
                continue;
            }
            s.tasks_run += 1;
            if row.matched_expected {
                s.matched_expected += 1;
            } else {
                s.unmatched_expected += 1;
            }
            if row.outcome == TaskOutcome::Error {
                s.errors += 1;
            }
            s.total_tokens += row.tokens;
            match row.cost_usd {
                Some(cost) => s.total_cost_usd += cost,
                None => s.cost_missing_tasks += 1,
            }
        }
        s
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalResult {
    pub schema_version: u32,
    pub run: RunIdentity,
    pub tasks: Vec<TaskResult>,
    pub summary: Summary,
}

impl EvalResult {
    /// Write `<run_id>.json` and `latest.json` under `dir`, refusing first if
    /// the required identity is missing.
    pub fn write(&self, dir: &Path) -> anyhow::Result<PathBuf> {
        let missing = self.run.missing_required();
        if !missing.is_empty() {
            bail!(
                "refusing to write a result without required identity: {}",
                missing.join(", ")
            );
        }
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        let path = dir.join(format!("{}.json", self.run.run_id));
        let bytes = serde_json::to_vec_pretty(self)?;
        std::fs::write(&path, &bytes)?;
        std::fs::write(dir.join("latest.json"), bytes)?;
        Ok(path)
    }

    pub fn summarize(tasks: &[TaskResult]) -> Summary {
        let rows: Vec<SummaryRow> = tasks
            .iter()
            .map(|t| SummaryRow {
                outcome: t.result,
                matched_expected: t.matched_expected,
                tokens: t.usage.tokens.total(),
                cost_usd: t.cost.rally_recorded_usd,
            })
            .collect();
        Summary::from_rows(&rows)
    }
}

impl Expected {
    /// Whether an observed outcome is the one the task was designed to produce.
    pub fn matches(self, outcome: TaskOutcome) -> bool {
        matches!(
            (self, outcome),
            (Expected::Pass, TaskOutcome::Pass)
                | (Expected::Fail, TaskOutcome::Fail)
                | (Expected::Timeout, TaskOutcome::Timeout)
                | (Expected::Interrupted, TaskOutcome::Interrupted)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity() -> RunIdentity {
        RunIdentity {
            run_id: "run-1".into(),
            started_at: "2026-12-10T00:00:00Z".into(),
            finished_at: "2026-12-10T00:00:01Z".into(),
            mode: RunMode::Mocked,
            adapter: AdapterIdentity {
                name: "stub".into(),
                version: "0.1.0".into(),
            },
            rally: RallyIdentity {
                binary: "/bin/rally".into(),
                binary_sha256: "abc".into(),
                version_line: "rally 2.3.1".into(),
                checkout_commit: "cd02d1e".into(),
                dirty: false,
                repo: None,
            },
            dataset: DatasetIdentity {
                name: "tiny".into(),
                version: "0.1.0".into(),
                manifest: "manifest.json".into(),
                manifest_sha256: "def".into(),
            },
            model: ModelIdentity {
                provider_id: "mock".into(),
                model_id: "m1".into(),
                variant: None,
            },
            model_parameters: Value::Null,
            tool_permissions: ToolPermissionsRecord {
                auto: true,
                agent: None,
                expected_tools: None,
            },
            context_configuration: ContextConfiguration {
                model_pin: "mock/m1".into(),
                model_context_limit: 100,
                model_output_limit: 10,
                config_files: vec![],
                env_names: vec![],
            },
            execution: ExecutionRecord {
                non_interactive: true,
                standalone: true,
                argv_template: vec!["rally".into(), "run".into()],
                working_directory: "/tmp".into(),
                concurrency: 1,
            },
            budget: Value::Null,
            notes: vec![],
        }
    }

    fn result_with(run: RunIdentity) -> EvalResult {
        EvalResult {
            schema_version: SCHEMA_VERSION,
            run,
            tasks: vec![],
            summary: EvalResult::summarize(&[]),
        }
    }

    #[test]
    fn refuses_to_write_without_model_commit_dataset_or_adapter() {
        let dir = crate::scratch::ScratchDir::create("rally-eval-result").unwrap();

        let mut no_model = identity();
        no_model.model.model_id = String::new();
        let err = result_with(no_model)
            .write(dir.path())
            .unwrap_err()
            .to_string();
        assert!(err.contains("model.model_id"), "{err}");

        let mut no_commit = identity();
        no_commit.rally.checkout_commit = "unknown".into();
        let err = result_with(no_commit)
            .write(dir.path())
            .unwrap_err()
            .to_string();
        assert!(err.contains("rally.checkout_commit"), "{err}");

        let mut no_dataset = identity();
        no_dataset.dataset.version = String::new();
        let err = result_with(no_dataset)
            .write(dir.path())
            .unwrap_err()
            .to_string();
        assert!(err.contains("dataset.version"), "{err}");

        let mut no_adapter = identity();
        no_adapter.adapter.name = String::new();
        let err = result_with(no_adapter)
            .write(dir.path())
            .unwrap_err()
            .to_string();
        assert!(err.contains("adapter.name"), "{err}");
    }

    #[test]
    fn writes_a_round_trippable_report() {
        let dir = crate::scratch::ScratchDir::create("rally-eval-result").unwrap();
        let path = result_with(identity()).write(dir.path()).unwrap();
        let read: EvalResult = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(read.run.run_id, "run-1");
        assert!(dir.path().join("latest.json").is_file());
    }

    #[test]
    fn expected_outcomes_match_only_their_own_outcome() {
        assert!(Expected::Pass.matches(TaskOutcome::Pass));
        assert!(!Expected::Pass.matches(TaskOutcome::Fail));
        assert!(Expected::Fail.matches(TaskOutcome::Fail));
    }

    #[test]
    fn run_modes_serialize_distinctly() {
        assert_eq!(
            serde_json::to_string(&RunMode::Mocked).unwrap(),
            "\"mocked\""
        );
        assert_eq!(serde_json::to_string(&RunMode::Live).unwrap(), "\"live\"");
        assert_eq!(
            serde_json::to_string(&RunMode::DryRun).unwrap(),
            "\"dry_run\""
        );
    }

    #[test]
    fn failed_tasks_stay_in_the_totals() {
        let rows = vec![
            SummaryRow {
                outcome: TaskOutcome::Pass,
                matched_expected: true,
                tokens: 10,
                cost_usd: Some(1.0),
            },
            SummaryRow {
                outcome: TaskOutcome::Fail,
                matched_expected: false,
                tokens: 5,
                cost_usd: None,
            },
            SummaryRow {
                outcome: TaskOutcome::Skipped,
                matched_expected: false,
                tokens: 100,
                cost_usd: Some(99.0),
            },
        ];
        let s = Summary::from_rows(&rows);
        assert_eq!(s.tasks_run, 2, "a failed task is still a run");
        assert_eq!(s.tasks_skipped, 1);
        assert_eq!(s.total_tokens, 15, "failed spend is not dropped");
        assert_eq!(s.total_cost_usd, 1.0);
        assert_eq!(s.cost_missing_tasks, 1);
        assert_eq!(s.unmatched_expected, 1);
    }

    #[test]
    fn a_subscription_route_never_labels_a_recorded_number_as_a_charge() {
        use crate::pricing::RouteKind;
        assert_eq!(
            CostKind::classify(Some(0.5), Some(0.25), RouteKind::Subscription),
            CostKind::ApiEquivalentEstimate
        );
        assert_eq!(
            CostKind::classify(Some(0.5), None, RouteKind::Subscription),
            CostKind::Unknown,
            "a subscription does not bill per token, so a catalog number is not a charge"
        );
        assert_eq!(
            CostKind::classify(Some(0.5), None, RouteKind::Api),
            CostKind::ActualCharge
        );
        assert_eq!(
            CostKind::classify(Some(0.0), None, RouteKind::Unknown),
            CostKind::Unknown,
            "an unknown route cannot turn a recorded number into a charge"
        );
        assert_eq!(
            CostKind::classify(Some(0.0), Some(0.06), RouteKind::Unknown),
            CostKind::ApiEquivalentEstimate
        );
        assert_eq!(
            CostKind::classify(None, Some(0.25), RouteKind::Api),
            CostKind::ApiEquivalentEstimate
        );
        assert_eq!(
            CostKind::classify(None, None, RouteKind::Unknown),
            CostKind::Unknown
        );
    }
}
