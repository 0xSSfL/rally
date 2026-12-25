"""Tests for the completed-run comparison and its quality gate."""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from search_validation.compare import (  # noqa: E402
    CORE_SCORE_KEYS,
    HISTORICAL_SCORE_KEYS,
    ComparisonError,
    compare,
    load_metrics,
    quality_gate_template,
    validate_quality_gate,
)
from search_validation.metrics import EXPECTED_MODEL, SCHEMA, UNKNOWN  # noqa: E402

PROMPT_SHA = "a" * 64
AGENT_SHA = "b" * 64


def metrics_doc(
    model: str = EXPECTED_MODEL,
    prompt_sha: str = PROMPT_SHA,
    agent_sha: str = AGENT_SHA,
    status: str = "completed",
    processed: object = 220,
    search_chars: object = 100,
    cost: object = 0.75,
) -> dict:
    return {
        "schema": SCHEMA,
        "task_identity": {
            "model": model,
            "reasoning_variant": "max",
            "prompt_sha256": prompt_sha,
            "agent_sha256": agent_sha,
        },
        "run": {"status": status},
        "usage": {
            "session_processed_tokens": processed,
            "recorded_cost_usd": cost,
            "usage_document": {
                "session_totals": {
                    "uncached_input_tokens": 121,
                    "cached_input_tokens": 53,
                    "cache_write_tokens": 1,
                    "output_tokens": 33,
                    "reasoning_tokens": 13,
                }
            },
            "compaction": {
                "tokens": {
                    "uncached_input_tokens": 100,
                    "cached_input_tokens": 50,
                    "cache_write_tokens": 0,
                    "output_tokens": 20,
                    "reasoning_tokens": 10,
                }
            },
            "unattributed_overhead": {"processed_tokens": 9},
        },
        "evidence": {"search_output_characters": search_chars, "fetch_output_characters": 10},
        "calls": {"calls_proposed": 5, "calls_completed": 4, "calls_failed": 1},
        "latency": {"session_wall_ms": 800, "tools": {"websearch": {"p50_ms": 175.0, "max_ms": 250}}},
    }


def gate(candidate_quality_not_worse: bool = True, citation_support_verified: bool = True) -> dict:
    return {
        "manual_review": {
            "reviewer": "Human Reviewer",
            "reviewed_at": "2026-12-20",
            "rubric_version": "research-rubric.v1",
            "scores": {name: 4 for name in HISTORICAL_SCORE_KEYS},
            "candidate_quality_not_worse": candidate_quality_not_worse,
            "citation_support_verified": citation_support_verified,
        }
    }


class GateTests(unittest.TestCase):
    def test_template_has_no_decisions(self) -> None:
        template = quality_gate_template()
        review = template["manual_review"]
        self.assertEqual(review["reviewer"], "")
        self.assertIsNone(review["candidate_quality_not_worse"])
        self.assertIsNone(review["citation_support_verified"])
        self.assertFalse(validate_quality_gate(template)["valid"])

    def test_explicit_gate_is_accepted_but_not_verified(self) -> None:
        result = validate_quality_gate(gate())
        self.assertTrue(result["valid"])
        self.assertTrue(result["asserted_by_reviewer"])
        self.assertFalse(result["verified_by_tooling"])

    def test_gate_requires_nonempty_reviewer(self) -> None:
        payload = gate()
        payload["manual_review"]["reviewer"] = "  "
        self.assertFalse(validate_quality_gate(payload)["valid"])

    def test_gate_requires_explicit_true_decisions(self) -> None:
        self.assertFalse(validate_quality_gate(gate(candidate_quality_not_worse=False))["valid"])
        self.assertFalse(validate_quality_gate(gate(citation_support_verified=False))["valid"])

    def test_all_none_scores_are_rejected(self) -> None:
        payload = gate()
        payload["manual_review"]["scores"] = {name: None for name in HISTORICAL_SCORE_KEYS}
        result = validate_quality_gate(payload)
        self.assertFalse(result["valid"])
        self.assertTrue(any("finite number" in reason for reason in result["reasons"]))

    def test_missing_historical_dimensions_are_rejected(self) -> None:
        payload = gate()
        for name in ("analytical_validity", "natural_darija"):
            payload["manual_review"]["scores"].pop(name)
        result = validate_quality_gate(payload)
        self.assertFalse(result["valid"])
        self.assertTrue(any("analytical_validity" in reason for reason in result["reasons"]))

    def test_core_profile_does_not_require_darija(self) -> None:
        payload = gate()
        for name in ("analytical_validity", "natural_darija"):
            payload["manual_review"]["scores"].pop(name)
        self.assertTrue(validate_quality_gate(payload, CORE_SCORE_KEYS)["valid"])

    def test_every_score_must_be_finite_and_in_range(self) -> None:
        for bad in (None, 6.0, -0.5, float("nan"), float("inf"), True, "4"):
            payload = gate()
            payload["manual_review"]["scores"]["citation_support"] = bad
            self.assertFalse(validate_quality_gate(payload)["valid"], repr(bad))

    def test_half_points_are_allowed(self) -> None:
        payload = gate()
        payload["manual_review"]["scores"]["analytical_validity"] = 4.5
        self.assertTrue(validate_quality_gate(payload)["valid"])


class CompareTests(unittest.TestCase):
    def test_matching_completed_runs_with_gate_allow_descriptive_delta(self) -> None:
        result = compare(metrics_doc(), metrics_doc(processed=200, search_chars=80), gate())
        self.assertTrue(result["efficiency_claims_allowed"])
        self.assertEqual(result["comparison_status"], "comparable")
        processed = result["metrics"]["processed_tokens"]
        self.assertEqual(processed["delta"], -20)
        self.assertEqual(processed["percent_change"], -9.09)
        self.assertIn("not statistical significance", result["efficiency_claim_scope"])

    def test_identity_mismatch_blocks(self) -> None:
        result = compare(metrics_doc(), metrics_doc(model="openai/other#max"), gate())
        self.assertFalse(result["efficiency_claims_allowed"])
        self.assertTrue(any("model" in reason for reason in result["efficiency_claims_blocked_reasons"]))

    def test_prompt_hash_mismatch_blocks(self) -> None:
        result = compare(metrics_doc(), metrics_doc(prompt_sha="c" * 64), gate())
        self.assertFalse(result["efficiency_claims_allowed"])
        self.assertTrue(any("prompt_sha256" in reason for reason in result["efficiency_claims_blocked_reasons"]))

    def test_incomplete_candidate_blocks(self) -> None:
        result = compare(metrics_doc(), metrics_doc(status="incomplete"), gate())
        self.assertFalse(result["efficiency_claims_allowed"])
        self.assertEqual(result["candidate"]["run_status"], "incomplete")

    def test_completed_status_with_completed_false_is_inconsistent(self) -> None:
        metrics = metrics_doc()
        metrics["run"]["completed"] = False
        result = compare(metrics, metrics_doc(), gate())
        self.assertFalse(result["efficiency_claims_allowed"])
        self.assertEqual(result["baseline"]["run_status"], "inconsistent")

    def test_missing_gate_blocks(self) -> None:
        result = compare(metrics_doc(), metrics_doc())
        self.assertFalse(result["efficiency_claims_allowed"])
        self.assertTrue(any("quality gate" in reason for reason in result["efficiency_claims_blocked_reasons"]))

    def test_disapproving_gate_blocks(self) -> None:
        result = compare(metrics_doc(), metrics_doc(), gate(candidate_quality_not_worse=False))
        self.assertFalse(result["efficiency_claims_allowed"])

    def test_unknown_usage_blocks_and_is_not_zero(self) -> None:
        result = compare(metrics_doc(), metrics_doc(processed=UNKNOWN), gate())
        self.assertFalse(result["efficiency_claims_allowed"])
        processed = result["metrics"]["processed_tokens"]
        self.assertFalse(processed["known"])
        self.assertEqual(processed["delta"], UNKNOWN)
        self.assertNotEqual(processed["delta"], 0)

    def test_unknown_side_effect_is_not_a_zero_delta(self) -> None:
        result = compare(metrics_doc(search_chars=UNKNOWN), metrics_doc(search_chars=5), gate())
        row = result["metrics"]["search_output_characters"]
        self.assertFalse(row["known"])
        self.assertEqual(row["delta"], UNKNOWN)

    def test_zero_baseline_has_no_percent_change(self) -> None:
        result = compare(metrics_doc(cost=0.0), metrics_doc(cost=0.5), gate())
        row = result["metrics"]["recorded_cost_usd"]
        self.assertEqual(row["delta"], 0.5)
        self.assertEqual(row["percent_change"], UNKNOWN)

    def test_load_metrics_rejects_unknown_schema(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "metrics.json"
            path.write_text(json.dumps({"schema": "other"}), encoding="utf-8")
            with self.assertRaises(ComparisonError):
                load_metrics(path)


class CliTests(unittest.TestCase):
    def test_gate_template_cli_prints_all_mandatory_scores(self) -> None:
        cli = Path(__file__).resolve().parents[1] / "compare_runs.py"
        completed = subprocess.run(
            [sys.executable, str(cli), "--print-gate-template"],
            capture_output=True,
            text=True,
        )
        self.assertEqual(completed.returncode, 0, completed.stderr)
        gate = json.loads(completed.stdout)
        self.assertEqual(set(gate["manual_review"]["scores"]), set(HISTORICAL_SCORE_KEYS))
        self.assertTrue(all(value is None for value in gate["manual_review"]["scores"].values()))


if __name__ == "__main__":
    unittest.main()
