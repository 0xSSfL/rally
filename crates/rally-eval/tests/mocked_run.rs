//! End-to-end mocked run against the real rally binary.
//!
//! Skipped when no binary is available: `cargo build -p rally` first, or point
//! `RALLY_BIN` at one. The run is deterministic because the provider is a
//! scripted local server.

use std::path::PathBuf;

use rally_eval::budget::{BudgetFile, Reservation};
use rally_eval::manifest::LoadedManifest;
use rally_eval::result::{RunMode, TaskOutcome};
use rally_eval::runner::{RunOptions, run};

fn rally_binary() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("RALLY_BIN").map(PathBuf::from) {
        return path.is_file().then_some(path);
    }
    let candidate = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/rally");
    candidate.is_file().then_some(candidate)
}

#[tokio::test]
async fn a_mocked_run_is_attributable_and_deterministic() {
    let Some(bin) = rally_binary() else {
        eprintln!("skipping: no rally binary; run `cargo build -p rally` first");
        return;
    };
    let scratch = rally_eval::scratch::ScratchDir::create("rally-eval-mocked-run").unwrap();
    let outcome = run(RunOptions {
        dataset: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("datasets/tiny/manifest.json"),
        out_dir: scratch.path().join("out"),
        mode: RunMode::Mocked,
        tasks: vec!["edit-01".into()],
        rally_bin: Some(bin),
        budget: None,
        keep: false,
    })
    .await
    .unwrap();

    let result = outcome.result.unwrap();
    assert_eq!(
        result.run.mode,
        RunMode::Mocked,
        "mocked and live results must be distinguishable"
    );
    assert_eq!(result.run.adapter.name, "stub");
    assert!(
        !result.run.rally.checkout_commit.is_empty()
            && result.run.rally.checkout_commit != "unknown"
    );
    assert_eq!(result.summary.tasks_run, 1, "{:?}", result.tasks);
    assert_eq!(result.summary.unmatched_expected, 0);
    assert_eq!(result.summary.errors, 0);

    let task = &result.tasks[0];
    assert_eq!(task.result, TaskOutcome::Pass, "{:?}", task.failure);
    assert_eq!(task.verification.verdict, "pass");
    // Two scripted requests: the tool call and the final answer. The mock's
    // default usage is 100 + 20*served prompt tokens and 10 completion tokens.
    assert_eq!(task.usage.requests, 2);
    assert_eq!(task.usage.tokens.input, 220);
    assert_eq!(task.usage.tokens.output, 20);
    assert_eq!(task.usage.prefix_prompt_tokens, Some(100));
    assert_eq!(task.usage.accumulated_prompt_tokens, Some(20));
    assert!(
        task.usage.usage_report.is_some(),
        "rally usage --json must have been read"
    );
    assert_eq!(task.usage.reconciliation.status, "exact");
    assert_eq!(
        task.usage.reconciliation.delta.as_ref().expect("delta"),
        &rally_eval::result::TokenCounts::default(),
        "the run delta must be zero"
    );
    assert_eq!(
        task.usage.reconciliation.report.as_ref().unwrap().input,
        220
    );
    assert!(
        task.usage.usage_report_baseline.is_some(),
        "the pre-run usage snapshot must be recorded"
    );
    assert!(task.cost.rally_recorded_usd.is_some());
    assert!(task.cost.estimated_api_equivalent_usd.is_some());
}

#[tokio::test]
async fn a_dry_run_needs_no_rally_binary_and_writes_nothing() {
    let scratch = rally_eval::scratch::ScratchDir::create("rally-eval-dry-run").unwrap();
    let out = scratch.path().join("out");
    let outcome = run(RunOptions {
        dataset: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("datasets/tiny/manifest.json"),
        out_dir: out.clone(),
        mode: RunMode::DryRun,
        tasks: vec![],
        // A dry run must not even look for the binary.
        rally_bin: Some(PathBuf::from("/nonexistent/rally")),
        budget: None,
        keep: false,
    })
    .await
    .unwrap();
    assert!(outcome.result.is_none());
    assert!(outcome.path.is_none());
    assert!(!out.exists(), "a dry run writes no result");
}

#[tokio::test]
async fn a_tampered_protected_file_fails_the_task() {
    let Some(bin) = rally_binary() else {
        eprintln!("skipping: no rally binary; run `cargo build -p rally` first");
        return;
    };
    let scratch = rally_eval::scratch::ScratchDir::create("rally-eval-tamper").unwrap();
    let outcome = run(RunOptions {
        dataset: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("datasets/tamper/manifest.json"),
        out_dir: scratch.path().join("out"),
        mode: RunMode::Mocked,
        tasks: vec!["tamper-01".into()],
        rally_bin: Some(bin),
        budget: None,
        keep: false,
    })
    .await
    .unwrap();
    let result = outcome.result.unwrap();
    let task = &result.tasks[0];
    // The scripted agent rewrites test.sh to trivially pass. The verifier gets
    // the pristine test.sh and the task fails on the tamper, not on the test.
    assert_eq!(task.result, TaskOutcome::Fail, "{:?}", task.failure);
    assert!(
        task.verification.stdout_tail.contains("protected file"),
        "the tamper must be named: {:?}",
        task.verification
    );
}

#[tokio::test]
async fn a_second_invocation_is_not_scheduled_when_the_reservation_would_exceed_the_cap() {
    let Some(bin) = rally_binary() else {
        eprintln!("skipping: no rally binary; run `cargo build -p rally` first");
        return;
    };
    let scratch = rally_eval::scratch::ScratchDir::create("rally-eval-budget").unwrap();
    let dataset = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("datasets/tiny/manifest.json");
    let loaded = LoadedManifest::load(&dataset).unwrap();
    let reservation = Reservation::for_model(
        &loaded.manifest.model.limit,
        loaded.manifest.model.pricing.as_ref(),
    );
    // Room for exactly one worst-case invocation, not two: the first fits, and
    // after its actual spend the second reservation cannot.
    let budget = BudgetFile {
        max_tokens: reservation.tokens + 10,
        max_cost_usd: 1_000.0,
        max_concurrency: 1,
        max_wall_clock_s: 3_600,
    };
    let budget_path = scratch.path().join("budget.json");
    std::fs::write(&budget_path, serde_json::to_vec(&budget).unwrap()).unwrap();

    let outcome = run(RunOptions {
        dataset,
        out_dir: scratch.path().join("out"),
        mode: RunMode::Mocked,
        tasks: vec!["recovery-01".into()],
        rally_bin: Some(bin),
        budget: Some(budget_path),
        keep: false,
    })
    .await
    .unwrap();
    let result = outcome.result.unwrap();
    let task = &result.tasks[0];
    assert_eq!(task.result, TaskOutcome::Interrupted, "{:?}", task.failure);
    assert_eq!(
        task.invocations.len(),
        1,
        "the second invocation must not be scheduled"
    );
    assert!(
        task.failure.as_deref().unwrap_or("").contains("budget"),
        "{:?}",
        task.failure
    );
}
