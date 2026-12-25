"""Parse an exported rally JSONL event trace into validation records.

The historical trace is a sequence of event objects, one per line:
``step_start``, ``tool_use``, ``step_finish``, ``retry`` and ``text``.
Parsing is deliberately tolerant of unknown event kinds and strict about
malformed JSON: a bad line is an error with its line number, never skipped.
"""

from __future__ import annotations

import json
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Iterable

from .metrics import UNKNOWN, as_known_int, normalize_tokens


class TraceError(ValueError):
    """Raised when a trace line is not valid JSON or has a broken shape."""


def load_jsonl(path: str | Path) -> list[dict[str, Any]]:
    events: list[dict[str, Any]] = []
    with open(path, "r", encoding="utf-8") as handle:
        for line_number, raw in enumerate(handle, start=1):
            line = raw.strip()
            if not line:
                continue
            try:
                event = json.loads(line)
            except json.JSONDecodeError as error:
                raise TraceError(f"{path}:{line_number}: invalid JSON: {error}") from error
            if not isinstance(event, dict):
                raise TraceError(f"{path}:{line_number}: event is not a JSON object")
            events.append(event)
    return events


@dataclass(frozen=True)
class ToolCall:
    call_id: str
    tool: str
    message_id: str
    status: str
    provider: str
    output: str
    input: dict[str, Any]
    truncated: Any
    provider_executed: Any
    started_ms: Any
    ended_ms: Any
    error_type: str
    error_message: str

    @property
    def signature_value(self) -> str:
        if self.tool in ("websearch", "search"):
            value = self.input.get("query")
        elif self.tool in ("webfetch", "fetch"):
            value = self.input.get("url")
        else:
            value = None
        if isinstance(value, str):
            return value
        return json.dumps(self.input, sort_keys=True, ensure_ascii=False)

    @property
    def signature(self) -> tuple[str, str]:
        return (self.tool, self.signature_value)

    @property
    def duration_ms(self) -> Any:
        if isinstance(self.started_ms, int) and isinstance(self.ended_ms, int):
            return max(0, self.ended_ms - self.started_ms)
        return UNKNOWN


@dataclass(frozen=True)
class StepUsage:
    message_id: str
    started_ms: Any
    finished_ms: Any
    reason: str
    cost: Any
    tokens: dict[str, Any]

    @property
    def wall_ms(self) -> Any:
        if isinstance(self.started_ms, int) and isinstance(self.finished_ms, int):
            return max(0, self.finished_ms - self.started_ms)
        return UNKNOWN


@dataclass(frozen=True)
class TextPart:
    message_id: str
    timestamp: Any
    text: str


@dataclass(frozen=True)
class RetryEvent:
    message_id: str
    attempt: Any
    error_type: str
    error_message: str
    timestamp: Any
    next_retry_at: Any


@dataclass
class Trace:
    path: str
    events: list[dict[str, Any]] = field(default_factory=list)
    calls: list[ToolCall] = field(default_factory=list)
    steps: list[StepUsage] = field(default_factory=list)
    texts: list[TextPart] = field(default_factory=list)
    retries: list[RetryEvent] = field(default_factory=list)
    step_starts: dict[str, int] = field(default_factory=dict)
    event_kinds: dict[str, int] = field(default_factory=dict)
    session_ids: list[str] = field(default_factory=list)

    @property
    def final_text(self) -> str:
        """All text parts of the last message that carried non-empty text.

        Parts of one message are joined in order with a newline. The
        historical trace has a single part; joining avoids keeping only the
        last chunk when a message is delivered in several parts.
        """
        last_message = ""
        for text in self.texts:
            if text.text.strip():
                last_message = text.message_id
        if not last_message:
            return ""
        chunks = [
            text.text
            for text in self.texts
            if text.message_id == last_message and text.text.strip()
        ]
        return "\n".join(chunks)

    @property
    def calls_by_tool(self) -> dict[str, int]:
        counts: dict[str, int] = {}
        for call in self.calls:
            counts[call.tool] = counts.get(call.tool, 0) + 1
        return counts

    @property
    def calls_by_message(self) -> dict[str, list[ToolCall]]:
        grouped: dict[str, list[ToolCall]] = {}
        for call in self.calls:
            grouped.setdefault(call.message_id, []).append(call)
        return grouped


def _as_dict(value: Any) -> dict[str, Any]:
    return value if isinstance(value, dict) else {}


def _input_of(state: dict[str, Any]) -> dict[str, Any]:
    value = state.get("input")
    if isinstance(value, dict):
        return value
    if isinstance(value, str):
        try:
            decoded = json.loads(value)
        except json.JSONDecodeError:
            return {"_raw": value}
        if isinstance(decoded, dict):
            return decoded
        return {"_raw": decoded}
    return {}


def _provider_of(state: dict[str, Any]) -> str:
    """Read the provider exactly where the audit found it, then close fallbacks."""
    metadata = _as_dict(state.get("metadata"))
    nested = metadata.get("metadata")
    if isinstance(nested, dict) and isinstance(nested.get("provider"), str) and nested["provider"]:
        return nested["provider"]
    if isinstance(metadata.get("provider"), str) and metadata["provider"]:
        return metadata["provider"]
    return UNKNOWN


def _truncated_of(state: dict[str, Any]) -> Any:
    metadata = _as_dict(state.get("metadata"))
    nested = metadata.get("metadata")
    if isinstance(nested, dict) and isinstance(nested.get("truncated"), bool):
        return nested["truncated"]
    if isinstance(metadata.get("truncated"), bool):
        return metadata["truncated"]
    return UNKNOWN


def _provider_executed_of(state: dict[str, Any]) -> Any:
    provider_call = _as_dict(state.get("providerCall"))
    value = provider_call.get("executed")
    return value if isinstance(value, bool) else UNKNOWN


def _error_of(state: dict[str, Any]) -> tuple[str, str]:
    error = state.get("error")
    if isinstance(error, dict):
        return (str(error.get("type") or "error"), str(error.get("message") or ""))
    if isinstance(error, str) and error:
        return ("error", error)
    return ("", "")


def _tool_call_of(part: dict[str, Any]) -> ToolCall:
    state = _as_dict(part.get("state"))
    started = _as_dict(state.get("time")).get("start")
    ended = _as_dict(state.get("time")).get("end")
    error_type, error_message = _error_of(state)
    output = state.get("output")
    return ToolCall(
        call_id=str(part.get("id") or ""),
        tool=str(part.get("tool") or UNKNOWN),
        message_id=str(part.get("messageID") or ""),
        status=str(state.get("status") or UNKNOWN),
        provider=_provider_of(state),
        output=output if isinstance(output, str) else "",
        input=_input_of(state),
        truncated=_truncated_of(state),
        provider_executed=_provider_executed_of(state),
        started_ms=as_known_int(started),
        ended_ms=as_known_int(ended),
        error_type=error_type,
        error_message=error_message,
    )


def parse_events(events: Iterable[dict[str, Any]], path: str = "<memory>") -> Trace:
    trace = Trace(path=path)
    trace.events = list(events)
    seen_sessions: list[str] = []
    for event in trace.events:
        kind = str(event.get("type") or UNKNOWN)
        trace.event_kinds[kind] = trace.event_kinds.get(kind, 0) + 1
        session_id = event.get("sessionID")
        if isinstance(session_id, str) and session_id and session_id not in seen_sessions:
            seen_sessions.append(session_id)
        part = _as_dict(event.get("part"))
        timestamp = as_known_int(event.get("timestamp"))
        if kind == "step_start":
            message_id = str(part.get("messageID") or "")
            if message_id and isinstance(timestamp, int):
                trace.step_starts[message_id] = timestamp
        elif kind == "step_finish":
            message_id = str(part.get("messageID") or "")
            cost = part.get("cost")
            trace.steps.append(
                StepUsage(
                    message_id=message_id,
                    started_ms=trace.step_starts.get(message_id, UNKNOWN),
                    finished_ms=timestamp,
                    reason=str(part.get("reason") or ""),
                    cost=cost if isinstance(cost, (int, float)) and not isinstance(cost, bool) else UNKNOWN,
                    tokens=normalize_tokens(part.get("tokens")),
                )
            )
        elif kind == "tool_use":
            trace.calls.append(_tool_call_of(part))
        elif kind == "text":
            text = part.get("text")
            trace.texts.append(
                TextPart(
                    message_id=str(part.get("messageID") or ""),
                    timestamp=timestamp,
                    text=text if isinstance(text, str) else "",
                )
            )
        elif kind == "retry":
            error = _as_dict(event.get("error"))
            trace.retries.append(
                RetryEvent(
                    message_id=str(event.get("messageID") or ""),
                    attempt=as_known_int(event.get("attempt")),
                    error_type=str(error.get("type") or ""),
                    error_message=str(error.get("message") or ""),
                    timestamp=timestamp,
                    next_retry_at=as_known_int(event.get("nextRetryAt")),
                )
            )
    trace.session_ids = seen_sessions
    return trace


def load_trace(path: str | Path) -> Trace:
    return parse_events(load_jsonl(path), path=str(path))
