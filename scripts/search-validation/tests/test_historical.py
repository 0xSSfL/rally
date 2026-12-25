"""End-to-end tests for the offline historical replay on a synthetic trace.

The synthetic trace is small enough to audit by hand. Every expected number is
either a literal from the fixture or ``len(<fixture text>)``; none is copied
from a real run.
"""

from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from search_validation.historical import call_reconciliation, replay  # noqa: E402
from search_validation.metrics import EXPECTED_MODEL, UNKNOWN, sha256_file  # noqa: E402
from search_validation.trace import parse_events  # noqa: E402

M1 = "msg1"
M2 = "msg2"
MRETRY = "msg-retry"
COMPACT = "msg-c"
HIT = "## [Example](https://a.example/x)\ncontent"
EMPTY_A = "No search results found. Please try a different query."
EMPTY_B = "No results found"
FETCH_OK = "0123456789"
FETCH_ERR = "403 https://user:secret@x.example"
FINAL_ANSWER = "Answer [X](https://a.example/x) and [dead](https://dead.example/q)."


def step_start(message_id: str, timestamp: int) -> dict:
    return {"type": "step_start", "timestamp": timestamp, "part": {"messageID": message_id}}


def step_finish(message_id: str, timestamp: int, tokens: dict, reason: str, cost: float) -> dict:
    return {
        "type": "step_finish",
        "timestamp": timestamp,
        "part": {"messageID": message_id, "reason": reason, "cost": cost, "tokens": tokens},
    }


def tool(
    call_id: str,
    tool_name: str,
    message_id: str,
    output: str,
    provider: str | None,
    start: int,
    end: int,
    input_value: dict,
    status: str = "completed",
    truncated: bool | None = False,
    executed: bool | None = True,
    error: str | None = None,
) -> dict:
    state: dict = {
        "status": status,
        "input": input_value,
        "output": output,
        "time": {"start": start, "end": end},
        "metadata": {},
    }
    nested: dict = {}
    if provider is not None:
        nested["provider"] = provider
    if truncated is not None:
        nested["truncated"] = truncated
    if nested:
        state["metadata"]["metadata"] = nested
    if executed is not None:
        state["providerCall"] = {"executed": executed}
    if error is not None:
        state["error"] = error
    return {
        "type": "tool_use",
        "timestamp": end,
        "part": {"id": call_id, "tool": tool_name, "messageID": message_id, "state": state},
    }


TOKENS_M1 = {"input": 10, "output": 5, "reasoning": 2, "cache": {"read": 3, "write": 1}}
TOKENS_M2 = {"input": 4, "output": 6, "reasoning": 1, "cache": {"read": 0, "write": 0}}
TOKENS_COMPACT = {"input": 100, "output": 20, "reasoning": 10, "cache": {"read": 50, "write": 0}}

EVENTS = [
    step_start(M1, 1000),
    tool("call1", "websearch", M1, HIT, provider="alpha", start=1100, end=1200, input_value={"query": "alpha query"}),
    tool(
        "call2",
        "websearch",
        M1,
        EMPTY_A,
        provider="beta",
        start=1150,
        end=1400,
        input_value={"query": "beta query"},
        executed=False,
    ),
    step_finish(M1, 1500, TOKENS_M1, "tool-calls", 0.5),
    step_start(MRETRY, 1600),
    {
        "type": "retry",
        "timestamp": 1650,
        "messageID": MRETRY,
        "attempt": 2,
        "nextRetryAt": 1800,
        "error": {"type": "provider.transport", "message": "Session WebSocket closed"},
    },
    step_start(M2, 1700),
    tool(
        "call3",
        "webfetch",
        M2,
        FETCH_OK,
        provider=None,
        start=1750,
        end=1950,
        input_value={"url": "https://b.example/y"},
        truncated=True,
        executed=False,
    ),
    tool(
        "call4",
        "webfetch",
        M2,
        "",
        provider=None,
        start=1760,
        end=1860,
        input_value={"url": "https://c.example/z"},
        status="error",
        truncated=None,
        executed=False,
        error=FETCH_ERR,
    ),
    tool(
        "call5",
        "websearch",
        M2,
        EMPTY_B,
        provider=None,
        start=1770,
        end=1900,
        input_value={"query": "gamma query"},
        truncated=False,
        executed=False,
    ),
    step_finish(M2, 2000, TOKENS_M2, "stop", 0),
    {"type": "text", "timestamp": 2100, "part": {"messageID": M2, "text": FINAL_ANSWER}},
]

SESSION = {
    "id": "ses_test",
    "title": "synthetic",
    "agent": "fixture-agent",
    "model": json.dumps({"id": "gpt-6-luna", "providerID": "openai", "variant": "max"}),
    "time_created": 200,
    "time_updated": 1000,
    "tokens_input": 121,
    "tokens_output": 33,
    "tokens_reasoning": 13,
    "tokens_cache_read": 53,
    "tokens_cache_write": 1,
    "cost": 0.75,
}

USAGE_MESSAGES = [
    {"id": M1, "type": "assistant", "tokens": TOKENS_M1},
    {"id": M2, "type": "assistant", "tokens": TOKENS_M2},
    {"id": COMPACT, "type": "compaction", "tokens": TOKENS_COMPACT},
]

PROMPT_TEXT = "Discuss the fixture idea with me, in Darija, and verify attributions.\n"
AGENT_TEXT = "# Fixture agent\n\nResearch carefully and cite exact sources.\n"


class HistoricalReplayTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls._temp = tempfile.TemporaryDirectory()
        root = Path(cls._temp.name)
        cls.trace_path = root / "trace.jsonl"
        cls.trace_path.write_text(
            "".join(json.dumps(event, ensure_ascii=False) + "\n" for event in EVENTS),
            encoding="utf-8",
        )
        cls.prompt_path = root / "prompt.txt"
        cls.prompt_path.write_text(PROMPT_TEXT, encoding="utf-8")
        cls.agent_path = root / "agent.md"
        cls.agent_path.write_text(AGENT_TEXT, encoding="utf-8")
        cls.usage_path = root / "baseline.json"
        cls.usage_path.write_text(
            json.dumps(
                {
                    "session": SESSION,
                    "usage_messages": USAGE_MESSAGES,
                    "trace_sha256": sha256_file(cls.trace_path),
                    "batches": [
                        {
                            "message": M1,
                            "tools": {"websearch": 2},
                            "characters": len(HIT) + len(EMPTY_A),
                            "wall_ms": 300,
                            "individual_latency_ms": {"p50": 175.0, "max": 250},
                        },
                        {
                            "message": M2,
                            "tools": {"webfetch": 2, "websearch": 1},
                            "characters": len(FETCH_OK) + len(EMPTY_B),
                            "wall_ms": 200,
                            "individual_latency_ms": {"p50": 130, "max": 200},
                        },
                    ],
                    "provider_outcomes": {
                        "alpha": {"calls": 1, "nonempty": 1, "reported_empty": 0, "reported_errors": 0},
                        "beta": {"calls": 1, "nonempty": 0, "reported_empty": 1, "reported_errors": 0},
                        "unknown": {"calls": 1, "nonempty": 0, "reported_empty": 1, "reported_errors": 0},
                    },
                    "calls": 5,
                    "unique_tool_inputs": 5,
                    "search_hit_occurrences": 1,
                    "unique_search_hit_urls": 1,
                    "repeated_result_urls": 0,
                    "fetch_success": 1,
                    "fetch_error": 1,
                    "fetch_truncated": 1,
                    "retrieval_chars": len(FETCH_OK),
                    "compaction_count": 1,
                    "session_wall_ms": 800,
                    "final_answer_words": len(FINAL_ANSWER.split()),
                },
                ensure_ascii=False,
            ),
            encoding="utf-8",
        )
        cls.report = replay(
            trace_path=cls.trace_path,
            usage_path=cls.usage_path,
            prompt_path=cls.prompt_path,
            agent_path=cls.agent_path,
        )

    @classmethod
    def tearDownClass(cls) -> None:
        cls._temp.cleanup()

    def test_run_completed(self) -> None:
        self.assertEqual(self.report["run"]["status"], "completed")
        self.assertTrue(self.report["run"]["completed"])
        self.assertTrue(self.report["run"]["all_tool_ids_settled"])

    def test_calls_reconciled(self) -> None:
        calls = self.report["calls"]
        self.assertEqual(calls["calls_proposed"], 5)
        self.assertEqual(calls["unique_call_ids"], 5)
        self.assertEqual(calls["duplicate_call_ids"], [])
        self.assertEqual(calls["missing_call_ids"], 0)
        self.assertEqual(calls["unsettled_call_ids"], [])
        self.assertEqual(calls["by_tool"], {"websearch": 3, "webfetch": 2})
        self.assertEqual(calls["calls_completed"], 4)
        self.assertEqual(calls["calls_failed"], 1)
        # No admission journal existed in the historical run.
        self.assertEqual(calls["calls_admitted"], UNKNOWN)
        self.assertEqual(calls["calls_deferred"], UNKNOWN)

    def test_provider_outcomes_are_granular_and_attempts_unknown(self) -> None:
        outcomes = self.report["provider_outcomes"]
        providers = outcomes["providers"]
        self.assertEqual(providers["alpha"]["nonempty"], 1)
        self.assertEqual(providers["beta"]["reported_empty"], 1)
        self.assertEqual(providers["unknown"]["reported_empty"], 1)
        for row in providers.values():
            self.assertEqual(row["attempts"], UNKNOWN)
            self.assertFalse(row["attempt_history_recorded"])
        self.assertTrue(outcomes["provider_attempts_unknown"])
        # Only search calls enter provider outcomes: the two fetches do not.
        self.assertEqual(outcomes["totals"]["calls"], 3)

    def test_evidence_is_characters_not_tokens(self) -> None:
        evidence = self.report["evidence"]
        self.assertEqual(evidence["search_output_characters"], len(HIT) + len(EMPTY_A) + len(EMPTY_B))
        self.assertEqual(evidence["fetch_output_characters"], len(FETCH_OK))
        self.assertEqual(evidence["fetch_success"], 1)
        self.assertEqual(evidence["fetch_error"], 1)
        self.assertEqual(evidence["fetch_truncated"], 1)
        self.assertEqual(evidence["unit"], "characters")
        self.assertFalse(evidence["is_model_tokens"])

    def test_usage_includes_compaction_once(self) -> None:
        usage = self.report["usage"]
        self.assertEqual(usage["trace_steps"]["processed_tokens"], 31)
        self.assertEqual(usage["session_processed_tokens"], 220)
        self.assertEqual(usage["compaction"]["processed_tokens"], 180)
        self.assertTrue(usage["compaction"]["included_in_session_total"])
        self.assertFalse(usage["compaction"]["added_again"])
        self.assertEqual(usage["unattributed_overhead"]["processed_tokens"], 9)
        self.assertEqual(usage["unattributed_overhead"]["tokens"]["uncached_input_tokens"], 7)
        self.assertEqual(usage["unattributed_overhead"]["tokens"]["output_tokens"], 2)
        self.assertFalse(usage["unattributed_overhead"]["title_overhead"]["confirmed"])
        self.assertTrue(usage["reconciliation"]["all_fields_balanced"])
        self.assertEqual(
            usage["reconciliation"]["processed_tokens"]["trace_plus_compaction_plus_other_plus_overhead"],
            220,
        )

    def test_missing_usage_is_unknown_not_zero(self) -> None:
        missing = self.report["usage"]["missing_usage"]
        self.assertTrue(missing)
        self.assertEqual({row["message_id"] for row in missing}, {MRETRY})
        for row in missing:
            self.assertEqual(row["provider_usage"], UNKNOWN)
            self.assertFalse(row["treated_as_zero"])

    def test_usage_only_message_is_named(self) -> None:
        usage_only = self.report["usage"]["usage_document"]["usage_only_messages"]
        self.assertEqual([row["message_id"] for row in usage_only], [COMPACT])
        self.assertEqual(usage_only[0]["kind"], "compaction")

    def test_citations_are_overlap_only(self) -> None:
        citations = self.report["citations"]
        self.assertEqual(citations["final_answer_words"], 4)
        self.assertEqual(citations["linked_also_seen_in_search"], ["https://a.example/x"])
        self.assertEqual(citations["linked_also_fetched"], [])
        self.assertEqual(citations["linked_unverified"], ["https://dead.example/q"])
        self.assertEqual(sorted(citations["fetched_not_linked"]), ["https://b.example/y", "https://c.example/z"])
        self.assertTrue(citations["automatic_check_is_not_quality_approval"])

    def test_baseline_cross_check_agrees(self) -> None:
        cross = self.report["baseline_cross_check"]
        self.assertTrue(cross["baseline_present"])
        self.assertEqual(cross["mismatches"], [])
        self.assertTrue(all(batch["characters"]["match"] for batch in cross["batches"]))
        self.assertTrue(all(batch["tools"]["match"] for batch in cross["batches"]))
        self.assertTrue(all(batch["p50_ms"]["match"] for batch in cross["batches"]))

    def test_task_identity_is_exact_and_complete(self) -> None:
        identity = self.report["task_identity"]
        self.assertEqual(identity["model"], EXPECTED_MODEL)
        self.assertTrue(identity["comparable"])
        self.assertEqual(identity["missing_identity_fields"], [])

    def test_admission_simulation_is_not_performed(self) -> None:
        self.assertFalse(self.report["admission_simulation"]["performed"])

    def test_without_usage_document_everything_missing_is_unknown(self) -> None:
        report = replay(trace_path=self.trace_path)
        self.assertFalse(report["usage"]["usage_document"]["available"])
        self.assertEqual(report["usage"]["compaction"]["count"], UNKNOWN)
        self.assertEqual(report["usage"]["session_processed_tokens"], UNKNOWN)
        self.assertEqual(report["task_identity"]["model"], UNKNOWN)
        self.assertFalse(report["task_identity"]["comparable"])
        # Provider outcomes still come from the trace itself.
        self.assertEqual(report["provider_outcomes"]["totals"]["calls"], 3)

    def test_duplicate_and_missing_call_ids_are_reported(self) -> None:
        events = [
            tool("dup", "websearch", M1, HIT, provider="alpha", start=1, end=2, input_value={"query": "a"}),
            tool("dup", "websearch", M1, HIT, provider="alpha", start=1, end=2, input_value={"query": "a"}),
            tool("", "websearch", M1, HIT, provider="alpha", start=1, end=2, input_value={"query": "b"}),
            tool(
                "pending",
                "websearch",
                M1,
                "",
                provider="alpha",
                start=1,
                end=2,
                input_value={"query": "c"},
                status="pending",
            ),
        ]
        calls = call_reconciliation(parse_events(events))
        self.assertEqual(calls["duplicate_call_ids"], ["dup"])
        self.assertEqual(calls["missing_call_ids"], 1)
        self.assertEqual(calls["unsettled_call_ids"], ["pending"])


if __name__ == "__main__":
    unittest.main()
