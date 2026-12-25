"""Tests for JSONL trace parsing."""

from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from search_validation.trace import TraceError, load_jsonl, parse_events  # noqa: E402


def step_start(message_id: str, timestamp: int) -> dict:
    return {"type": "step_start", "timestamp": timestamp, "part": {"messageID": message_id}}


def step_finish(
    message_id: str,
    timestamp: int,
    tokens: dict | None = None,
    reason: str = "tool-calls",
    cost: float = 0,
) -> dict:
    return {
        "type": "step_finish",
        "timestamp": timestamp,
        "part": {
            "messageID": message_id,
            "reason": reason,
            "cost": cost,
            "tokens": tokens if tokens is not None else {"input": 1, "output": 1, "reasoning": 0, "cache": {"read": 0, "write": 0}},
        },
    }


def tool(
    call_id: str,
    tool_name: str,
    message_id: str,
    output: str,
    status: str = "completed",
    provider: str | None = "alpha",
    start: int = 100,
    end: int = 200,
    truncated: bool | None = False,
    executed: bool | None = True,
    input_value: dict | None = None,
    error: str | None = None,
) -> dict:
    state: dict = {
        "status": status,
        "input": input_value if input_value is not None else {"query": f"q-{call_id}"},
        "output": output,
        "metadata": {},
        "time": {"start": start, "end": end},
    }
    if provider is not None:
        state["metadata"]["metadata"] = {"provider": provider, "truncated": truncated}
    if executed is not None:
        state["providerCall"] = {"executed": executed}
    if error is not None:
        state["error"] = error
    return {
        "type": "tool_use",
        "timestamp": end,
        "part": {"id": call_id, "tool": tool_name, "messageID": message_id, "state": state},
    }


class ParseEventsTests(unittest.TestCase):
    def test_provider_paths_and_fallbacks(self) -> None:
        events = [
            tool("c1", "websearch", "m1", "hit", provider="alpha"),
            tool("c2", "websearch", "m1", "hit", provider="beta"),
            {
                "type": "tool_use",
                "part": {
                    "id": "c3",
                    "tool": "websearch",
                    "messageID": "m1",
                    "state": {
                        "status": "completed",
                        "output": "hit",
                        "metadata": {"provider": "gamma"},
                    },
                },
            },
            {
                "type": "tool_use",
                "part": {
                    "id": "c4",
                    "tool": "websearch",
                    "messageID": "m1",
                    "state": {"status": "completed", "output": "hit", "metadata": {}},
                },
            },
        ]
        trace = parse_events(events)
        self.assertEqual([call.provider for call in trace.calls], ["alpha", "beta", "gamma", "unknown"])

    def test_call_fields(self) -> None:
        trace = parse_events(
            [
                tool(
                    "c1",
                    "websearch",
                    "m1",
                    "some output",
                    truncated=False,
                    executed=False,
                    start=1000,
                    end=1250,
                    input_value={"query": "exact query"},
                )
            ]
        )
        call = trace.calls[0]
        self.assertEqual(call.call_id, "c1")
        self.assertEqual(call.tool, "websearch")
        self.assertEqual(call.output, "some output")
        self.assertEqual(call.provider_executed, False)
        self.assertEqual(call.truncated, False)
        self.assertEqual(call.duration_ms, 250)
        self.assertEqual(call.signature, ("websearch", "exact query"))

    def test_step_wall_and_final_text(self) -> None:
        trace = parse_events(
            [
                step_start("m1", 1000),
                step_finish("m1", 1500, reason="tool-calls"),
                {"type": "text", "timestamp": 1600, "part": {"messageID": "m1", "text": "first"}},
                {"type": "text", "timestamp": 1700, "part": {"messageID": "m1", "text": "final answer"}},
                {"type": "text", "timestamp": 1800, "part": {"messageID": "m1", "text": "   "}},
                {"type": "retry", "timestamp": 1900, "messageID": "m2", "attempt": 2, "error": {"type": "provider.transport", "message": "closed"}},
            ]
        )
        self.assertEqual(trace.steps[0].wall_ms, 500)
        self.assertEqual(trace.final_text, "first\nfinal answer")
        self.assertEqual(trace.retries[0].attempt, 2)
        self.assertEqual(trace.retries[0].error_type, "provider.transport")
        self.assertEqual(trace.event_kinds["retry"], 1)

    def test_unknown_event_kinds_are_kept(self) -> None:
        trace = parse_events([{"type": "future_event", "part": {}}])
        self.assertEqual(trace.event_kinds, {"future_event": 1})
        self.assertEqual(trace.calls, [])

    def test_missing_tokens_are_unknown(self) -> None:
        trace = parse_events([step_start("m1", 1), {"type": "step_finish", "timestamp": 2, "part": {"messageID": "m1"}}])
        self.assertEqual(trace.steps[0].tokens["uncached_input_tokens"], "unknown")

    def test_session_ids_are_collected_once(self) -> None:
        trace = parse_events(
            [
                {"type": "step_start", "sessionID": "s1", "part": {"messageID": "m1"}},
                {"type": "step_finish", "sessionID": "s1", "part": {"messageID": "m1"}},
            ]
        )
        self.assertEqual(trace.session_ids, ["s1"])


class LoadJsonlTests(unittest.TestCase):
    def test_blank_lines_are_skipped(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "trace.jsonl"
            path.write_text('{"type":"a"}\n\n{"type":"b"}\n', encoding="utf-8")
            self.assertEqual([event["type"] for event in load_jsonl(path)], ["a", "b"])

    def test_invalid_json_reports_line_number(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "trace.jsonl"
            path.write_text('{"type":"a"}\nnot json\n', encoding="utf-8")
            with self.assertRaises(TraceError) as raised:
                load_jsonl(path)
            self.assertIn(":2:", str(raised.exception))

    def test_non_object_line_is_an_error(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "trace.jsonl"
            path.write_text("[1, 2]\n", encoding="utf-8")
            with self.assertRaises(TraceError):
                load_jsonl(path)


if __name__ == "__main__":
    unittest.main()
