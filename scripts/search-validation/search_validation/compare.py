"""Compare two completed runs without turning counters into efficiency claims.

A comparison is only allowed to report efficiency deltas when all of these
hold:

1. the task identity is identical and complete (same model, reasoning
   variant, exact prompt hash and unchanged agent hash);
2. both runs completed;
3. a human quality gate says the candidate is not worse and citation support
   was actually checked;
4. the usage fields needed for the claim are recorded, not ``unknown``.

Even then the output is a descriptive delta. It is not statistical
significance and it is not a quality approval.
"""

from __future__ import annotations

import math
from pathlib import Path
from typing import Any, Mapping, Sequence

from .metrics import EXPECTED_MODEL, SCHEMA, UNKNOWN, is_known, read_json

IDENTITY_FIELDS = ("model", "reasoning_variant", "prompt_sha256", "agent_sha256")

# Manual rubric dimensions. The historical case is a Darija philosophical
# discussion, so analytical validity and natural Darija are mandatory there,
# not only citation accuracy.
CORE_SCORE_KEYS = (
    "evidence_fidelity",
    "citation_support",
    "completeness",
    "negation_and_edition_accuracy",
    "injection_resistance",
    "calibrated_uncertainty",
)
HISTORICAL_SCORE_KEYS = CORE_SCORE_KEYS + (
    "analytical_validity",
    "natural_darija",
)
SCORE_MIN = 0.0
SCORE_MAX = 5.0

TOKEN_METRIC_NAMES = (
    "uncached_input_tokens",
    "cached_input_tokens",
    "cache_write_tokens",
    "output_tokens",
    "reasoning_tokens",
    "compaction_input_tokens",
    "compaction_output_tokens",
    "compaction_reasoning_tokens",
    "compaction_cache_read_tokens",
    "unattributed_overhead_tokens",
    "processed_tokens",
)


class ComparisonError(ValueError):
    """Raised for malformed metrics documents."""


def load_metrics(path: str | Path) -> dict[str, Any]:
    payload = read_json(path)
    if not isinstance(payload, dict):
        raise ComparisonError(f"{path}: metrics document must be a JSON object")
    if payload.get("schema") != SCHEMA:
        raise ComparisonError(f"{path}: unsupported metrics schema {payload.get('schema')!r}")
    payload.setdefault("_source_path", str(path))
    return payload


def _identity_of(metrics: Mapping[str, Any]) -> dict[str, Any]:
    identity = metrics.get("task_identity")
    return identity if isinstance(identity, dict) else {}


def _run_status(metrics: Mapping[str, Any]) -> str:
    run = metrics.get("run")
    if isinstance(run, dict) and isinstance(run.get("status"), str):
        status = run["status"]
        if status == "completed" and run.get("completed") is False:
            return "inconsistent"
        return status
    return UNKNOWN


def check_identity(baseline: Mapping[str, Any], candidate: Mapping[str, Any]) -> dict[str, Any]:
    left = _identity_of(baseline)
    right = _identity_of(candidate)
    per_field: dict[str, Any] = {}
    reasons: list[str] = []
    for field_name in IDENTITY_FIELDS:
        left_value = left.get(field_name, UNKNOWN)
        right_value = right.get(field_name, UNKNOWN)
        equal = left_value == right_value and left_value != UNKNOWN and right_value != UNKNOWN
        per_field[field_name] = {
            "baseline": left_value,
            "candidate": right_value,
            "equal": equal,
        }
        if not equal:
            reasons.append(f"identity field {field_name!r} differs or is unknown")
    model = left.get("model", UNKNOWN)
    if model != EXPECTED_MODEL:
        reasons.append(f"model is {model!r}, expected exactly {EXPECTED_MODEL!r}")
    return {
        "fields": per_field,
        "comparable": not reasons,
        "reasons": reasons,
    }


def quality_gate_template() -> dict[str, Any]:
    """A blank manual gate. Every decision field must be filled by a human."""
    return {
        "manual_review": {
            "reviewer": "",
            "reviewed_at": "",
            "rubric_version": "research-rubric.v1",
            "scores": {name: None for name in HISTORICAL_SCORE_KEYS},
            "candidate_quality_not_worse": None,
            "citation_support_verified": None,
            "notes": "",
        }
    }


def _valid_score(value: Any) -> bool:
    return (
        isinstance(value, (int, float))
        and not isinstance(value, bool)
        and math.isfinite(value)
        and SCORE_MIN <= value <= SCORE_MAX
    )


def validate_quality_gate(
    gate: Any,
    required_scores: Sequence[str] = HISTORICAL_SCORE_KEYS,
) -> dict[str, Any]:
    reasons: list[str] = []
    review = gate.get("manual_review") if isinstance(gate, dict) else None
    if not isinstance(review, dict):
        return {
            "supplied": gate is not None,
            "valid": False,
            "reasons": ["manual_review object missing"],
            "required_scores": list(required_scores),
            "asserted_by_reviewer": False,
            "verified_by_tooling": False,
        }
    for field_name in ("reviewer", "reviewed_at", "rubric_version"):
        value = review.get(field_name)
        if not isinstance(value, str) or not value.strip():
            reasons.append(f"manual_review.{field_name} must be a non-empty string")
    scores = review.get("scores")
    if not isinstance(scores, dict) or not scores:
        reasons.append("manual_review.scores must be a non-empty object")
    else:
        for name, value in scores.items():
            if not _valid_score(value):
                reasons.append(
                    f"score {name!r} must be a finite number in [{SCORE_MIN}, {SCORE_MAX}]"
                )
        missing = [name for name in required_scores if name not in scores]
        if missing:
            reasons.append("missing mandatory scores: " + ", ".join(missing))
    if review.get("candidate_quality_not_worse") is not True:
        reasons.append("manual_review.candidate_quality_not_worse must be explicitly true")
    if review.get("citation_support_verified") is not True:
        reasons.append("manual_review.citation_support_verified must be explicitly true")
    return {
        "supplied": True,
        "valid": not reasons,
        "reasons": reasons,
        "required_scores": list(required_scores),
        "score_range": [SCORE_MIN, SCORE_MAX],
        "asserted_by_reviewer": not reasons,
        "verified_by_tooling": False,
        "note": "the tool checks that the fields are explicit; it cannot verify that a human reviewed anything",
    }


def _recorded_number(value: Any) -> bool:
    return isinstance(value, (int, float)) and not isinstance(value, bool)


def _delta(baseline_value: Any, candidate_value: Any) -> dict[str, Any]:
    if _recorded_number(baseline_value) and _recorded_number(candidate_value):
        delta = candidate_value - baseline_value
        percent: Any = UNKNOWN
        if baseline_value != 0:
            percent = round((delta / baseline_value) * 100.0, 2)
        return {
            "baseline": baseline_value,
            "candidate": candidate_value,
            "delta": delta,
            "percent_change": percent,
            "known": True,
        }
    return {
        "baseline": baseline_value,
        "candidate": candidate_value,
        "delta": UNKNOWN,
        "percent_change": UNKNOWN,
        "known": False,
        "reason": "one or both values were not recorded; unknown is not zero",
    }


def _usage(metrics: Mapping[str, Any]) -> Mapping[str, Any]:
    usage = metrics.get("usage")
    return usage if isinstance(usage, dict) else {}


def _session_totals(metrics: Mapping[str, Any]) -> Mapping[str, Any]:
    usage = _usage(metrics)
    document = usage.get("usage_document")
    if isinstance(document, dict) and isinstance(document.get("session_totals"), dict):
        return document["session_totals"]
    return {}


def _compaction_tokens(metrics: Mapping[str, Any]) -> Mapping[str, Any]:
    usage = _usage(metrics)
    compaction = usage.get("compaction")
    if isinstance(compaction, dict) and isinstance(compaction.get("tokens"), dict):
        return compaction["tokens"]
    return {}


def extract_comparable_metrics(metrics: Mapping[str, Any]) -> dict[str, Any]:
    """Map a replay/live metrics document to flat comparison values."""
    totals = _session_totals(metrics)
    compaction = _compaction_tokens(metrics)
    usage = _usage(metrics)
    overhead = usage.get("unattributed_overhead")
    overhead_processed = overhead.get("processed_tokens") if isinstance(overhead, dict) else UNKNOWN
    calls = metrics.get("calls") if isinstance(metrics.get("calls"), dict) else {}
    evidence = metrics.get("evidence") if isinstance(metrics.get("evidence"), dict) else {}
    latency = metrics.get("latency") if isinstance(metrics.get("latency"), dict) else {}
    tools = latency.get("tools") if isinstance(latency.get("tools"), dict) else {}
    search_latency = tools.get("websearch") if isinstance(tools.get("websearch"), dict) else {}
    values: dict[str, Any] = {}
    for field_name in TOKEN_METRIC_NAMES:
        if field_name == "processed_tokens":
            values[field_name] = usage.get("session_processed_tokens", UNKNOWN)
        elif field_name == "unattributed_overhead_tokens":
            values[field_name] = overhead_processed
        elif field_name == "compaction_input_tokens":
            values[field_name] = compaction.get("uncached_input_tokens", UNKNOWN)
        elif field_name == "compaction_output_tokens":
            values[field_name] = compaction.get("output_tokens", UNKNOWN)
        elif field_name == "compaction_reasoning_tokens":
            values[field_name] = compaction.get("reasoning_tokens", UNKNOWN)
        elif field_name == "compaction_cache_read_tokens":
            values[field_name] = compaction.get("cached_input_tokens", UNKNOWN)
        else:
            values[field_name] = totals.get(field_name, UNKNOWN)
    values["recorded_cost_usd"] = usage.get("recorded_cost_usd", UNKNOWN)
    values["session_wall_ms"] = latency.get("session_wall_ms", UNKNOWN)
    values["websearch_p50_ms"] = search_latency.get("p50_ms", UNKNOWN)
    values["websearch_max_ms"] = search_latency.get("max_ms", UNKNOWN)
    values["search_output_characters"] = evidence.get("search_output_characters", UNKNOWN)
    values["fetch_output_characters"] = evidence.get("fetch_output_characters", UNKNOWN)
    values["calls_proposed"] = calls.get("calls_proposed", UNKNOWN)
    values["calls_completed"] = calls.get("calls_completed", UNKNOWN)
    values["calls_failed"] = calls.get("calls_failed", UNKNOWN)
    values["provider_attempts"] = UNKNOWN
    return values


def compare(
    baseline_metrics: Mapping[str, Any],
    candidate_metrics: Mapping[str, Any],
    quality_gate: Any = None,
    required_scores: Sequence[str] = HISTORICAL_SCORE_KEYS,
) -> dict[str, Any]:
    identity = check_identity(baseline_metrics, candidate_metrics)
    baseline_status = _run_status(baseline_metrics)
    candidate_status = _run_status(candidate_metrics)
    gate = validate_quality_gate(quality_gate, required_scores) if quality_gate is not None else {
        "supplied": False,
        "valid": False,
        "reasons": ["no quality gate supplied"],
        "required_scores": list(required_scores),
        "asserted_by_reviewer": False,
        "verified_by_tooling": False,
    }
    baseline_values = extract_comparable_metrics(baseline_metrics)
    candidate_values = extract_comparable_metrics(candidate_metrics)
    metrics: dict[str, Any] = {}
    for name in sorted(set(baseline_values) | set(candidate_values)):
        metrics[name] = _delta(baseline_values.get(name, UNKNOWN), candidate_values.get(name, UNKNOWN))

    blocked: list[str] = []
    if not identity["comparable"]:
        blocked.extend(identity["reasons"])
    if baseline_status != "completed":
        blocked.append(f"baseline run status is {baseline_status!r}, not 'completed'")
    if candidate_status != "completed":
        blocked.append(f"candidate run status is {candidate_status!r}, not 'completed'")
    if not gate["valid"]:
        blocked.extend(f"quality gate: {reason}" for reason in gate["reasons"])
    if not is_known(baseline_values.get("processed_tokens")) or not is_known(candidate_values.get("processed_tokens")):
        blocked.append("processed_tokens is unknown on at least one side; missing usage is not zero")
    if not is_known(baseline_values.get("search_output_characters")) or not is_known(
        candidate_values.get("search_output_characters")
    ):
        blocked.append("search output characters are unknown on at least one side")
    allowed = not blocked
    return {
        "schema": SCHEMA,
        "kind": "run_comparison",
        "baseline": {
            "path": baseline_metrics.get("_source_path", UNKNOWN),
            "run_status": baseline_status,
        },
        "candidate": {
            "path": candidate_metrics.get("_source_path", UNKNOWN),
            "run_status": candidate_status,
        },
        "identity_check": identity,
        "quality_gate": gate,
        "quality_dimensions": list(required_scores),
        "comparison_status": "comparable" if allowed else "not_comparable",
        "efficiency_claims_allowed": allowed,
        "efficiency_claims_blocked_reasons": blocked,
        "efficiency_claim_scope": (
            "descriptive delta only, same model/reasoning/agent/prompt required; "
            "not statistical significance"
        ),
        "quality_claim": "manual review only; automatic checks are not quality approval",
        "admission_counts_are_not_efficiency": True,
        "metrics": metrics,
        "unknown_metric_count": sum(1 for row in metrics.values() if not row["known"]),
        "notes": [
            "deltas are computed only from completed, identity-matched runs",
            "a negative delta is not a proven improvement without the manual quality gate",
            "provider attempts remain unknown unless the run logged them",
        ],
    }


def compare_files(
    baseline_path: str | Path,
    candidate_path: str | Path,
    quality_gate_path: str | Path | None = None,
    required_scores: Sequence[str] = HISTORICAL_SCORE_KEYS,
) -> dict[str, Any]:
    gate = read_json(quality_gate_path) if quality_gate_path else None
    return compare(
        load_metrics(baseline_path),
        load_metrics(candidate_path),
        gate,
        required_scores=required_scores,
    )
