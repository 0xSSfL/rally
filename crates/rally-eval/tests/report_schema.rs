//! Golden report schema.
//!
//! `tests/golden/result.json` is a committed mocked-run report with volatile
//! values (paths, ids, timestamps, hashes, ports) normalised. The test proves
//! the golden still deserializes into the current schema and still carries every
//! field the evaluation protocol requires. A renamed or removed field breaks it.

use serde_json::Value;

use rally_eval::result::EvalResult;

/// Every required field of a result report, by JSON pointer.
const REQUIRED: &[&str] = &[
    // run identity
    "/run/run_id",
    "/run/started_at",
    "/run/finished_at",
    "/run/mode",
    "/run/adapter/name",
    "/run/adapter/version",
    "/run/rally/binary",
    "/run/rally/binary_sha256",
    "/run/rally/version_line",
    "/run/rally/checkout_commit",
    "/run/rally/dirty",
    "/run/dataset/name",
    "/run/dataset/version",
    "/run/dataset/manifest",
    "/run/dataset/manifest_sha256",
    "/run/model/provider_id",
    "/run/model/model_id",
    "/run/model/variant",
    "/run/model_parameters",
    "/run/tool_permissions/auto",
    "/run/tool_permissions/agent",
    "/run/tool_permissions/expected_tools",
    "/run/context_configuration/model_pin",
    "/run/context_configuration/model_context_limit",
    "/run/context_configuration/model_output_limit",
    "/run/context_configuration/config_files",
    "/run/context_configuration/env_names",
    "/run/execution/non_interactive",
    "/run/execution/standalone",
    "/run/execution/argv_template",
    "/run/execution/concurrency",
    "/run/budget",
    // task record
    "/tasks/0/id",
    "/tasks/0/category",
    "/tasks/0/result",
    "/tasks/0/expected",
    "/tasks/0/matched_expected",
    "/tasks/0/task_spec/text",
    "/tasks/0/task_spec/text_sha256",
    "/tasks/0/task_spec/fixture_sha256",
    "/tasks/0/task_spec/verify",
    "/tasks/0/task_spec/timeout_s",
    "/tasks/0/task_spec/invocations/0/message_sha256",
    "/tasks/0/workspace/files",
    "/tasks/0/workspace/sha256",
    "/tasks/0/invocations/0/argv",
    "/tasks/0/invocations/0/exit",
    "/tasks/0/invocations/0/timed_out",
    "/tasks/0/invocations/0/duration_ms",
    "/tasks/0/invocations/0/stdout_sha256",
    "/tasks/0/usage/requests",
    "/tasks/0/usage/tokens",
    "/tasks/0/usage/prefix_prompt_tokens",
    "/tasks/0/usage/accumulated_prompt_tokens",
    "/tasks/0/usage/split_source",
    "/tasks/0/usage/usage_report_baseline",
    "/tasks/0/usage/usage_report",
    "/tasks/0/usage/reconciliation/status",
    "/tasks/0/usage/reconciliation/cost_partial",
    "/tasks/0/usage/missing",
    "/tasks/0/cost/rally_recorded_usd",
    "/tasks/0/cost/estimated_api_equivalent_usd",
    "/tasks/0/cost/pricing_provenance",
    "/tasks/0/cost/pricing_basis",
    "/tasks/0/cost/resolved_route",
    "/tasks/0/cost/cost_kind",
    "/tasks/0/cost/estimate_unknown_reason",
    "/tasks/0/tool_calls",
    "/tasks/0/verification/verdict",
    "/tasks/0/verification/expected",
    "/tasks/0/verification/matched_expected",
    "/tasks/0/failure",
    // summary
    "/summary/tasks_total",
    "/summary/tasks_run",
    "/summary/tasks_skipped",
    "/summary/matched_expected",
    "/summary/unmatched_expected",
    "/summary/errors",
    "/summary/total_tokens",
    "/summary/total_cost_usd",
    "/summary/cost_missing_tasks",
];

#[test]
fn the_golden_report_deserializes_and_carries_every_required_field() {
    let golden: Value =
        serde_json::from_str(include_str!("golden/result.json")).expect("golden is JSON");
    let parsed: EvalResult =
        serde_json::from_value(golden).expect("golden must match the current schema");
    assert_eq!(parsed.schema_version, rally_eval::result::SCHEMA_VERSION);
    let value = serde_json::to_value(&parsed).unwrap();
    for path in REQUIRED {
        assert!(
            value.pointer(path).is_some(),
            "missing required field {path}"
        );
    }
}

#[test]
fn the_report_has_no_unexpected_top_level_fields() {
    let golden: Value = serde_json::from_str(include_str!("golden/result.json")).unwrap();
    let keys: Vec<&str> = golden
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, vec!["schema_version", "run", "tasks", "summary"]);
}
