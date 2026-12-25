"""Offline replay and reconciliation of an exported historical rally trace.

The replay answers one question: *what can the retained records actually
prove?* It never reruns a model, never contacts a provider, never reads
rally's production database, and never turns an admission simulation into an
efficiency claim.

Recorded text lengths are characters, not model tokens. A provider outcome
is the outcome rally recorded, not a reclassification of remote responses
whose bodies were not retained. Usage that was not logged is ``unknown``,
never zero.
"""

from __future__ import annotations

import json
import re
import statistics
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Iterable, Mapping, Sequence

from .metrics import (
    EXPECTED_MODEL,
    SCHEMA,
    UNKNOWN,
    USAGE_FIELDS,
    as_known_int,
    is_known,
    normalize_tokens,
    processed_tokens,
    recorded_empty,
    sha256_file,
    sum_known,
    usage_is_recorded,
)
from .trace import Trace, ToolCall, load_trace

URL_RE = re.compile(r"https?://[^\s)\]\"'<>]+")
MD_LINK_RE = re.compile(r"\[[^\]]*\]\((https?://[^)\s]+)\)")
TRAILING_PUNCTUATION = ".,;:!?"
COMPACT_TOOL_NAMES = ("websearch", "search")
FETCH_TOOL_NAMES = ("webfetch", "fetch")


# ---------------------------------------------------------------------------
# Usage documents
# ---------------------------------------------------------------------------


@dataclass
class UsageMessage:
    message_id: str
    kind: str
    tokens: dict[str, Any]

    @property
    def processed(self) -> Any:
        return processed_tokens(self.tokens)


@dataclass
class UsageDocument:
    path: str
    session_totals: dict[str, Any] = field(
        default_factory=lambda: {field_name: UNKNOWN for field_name in USAGE_FIELDS}
    )
    messages: list[UsageMessage] = field(default_factory=list)
    cost: Any = UNKNOWN
    time_created: Any = UNKNOWN
    time_updated: Any = UNKNOWN
    session_id: str = ""
    model: str = ""
    raw_keys: list[str] = field(default_factory=list)

    @property
    def session_wall_ms(self) -> Any:
        if isinstance(self.time_created, int) and isinstance(self.time_updated, int):
            return max(0, self.time_updated - self.time_created)
        return UNKNOWN


def _session_totals_from_session(session: Mapping[str, Any]) -> dict[str, Any]:
    return {
        "uncached_input_tokens": as_known_int(session.get("tokens_input")),
        "cached_input_tokens": as_known_int(session.get("tokens_cache_read")),
        "cache_write_tokens": as_known_int(session.get("tokens_cache_write")),
        "output_tokens": as_known_int(session.get("tokens_output")),
        "reasoning_tokens": as_known_int(session.get("tokens_reasoning")),
    }


def _usage_message_from_row(row: Mapping[str, Any]) -> UsageMessage:
    message_id = row.get("id")
    kind = row.get("type")
    return UsageMessage(
        message_id=message_id if isinstance(message_id, str) else "",
        kind=kind if isinstance(kind, str) else "unknown",
        tokens=normalize_tokens(row.get("tokens")),
    )


def load_usage_document(path: str | Path) -> UsageDocument:
    """Accept the audit's baseline.json shape or a generic usage export.

    Supported shapes::

        {"session": {...token fields...}, "usage_messages": [{id,type,tokens}]}
        {"session_totals": {...}, "usage_messages": [{id,type,tokens}]}

    Nothing is assumed: an absent field stays unknown.
    """
    raw = json.loads(Path(path).read_text(encoding="utf-8"))
    if not isinstance(raw, dict):
        raise ValueError(f"{path}: usage document must be a JSON object")
    document = UsageDocument(path=str(path), raw_keys=sorted(raw))
    session = raw.get("session")
    if isinstance(session, dict):
        document.session_totals = _session_totals_from_session(session)
        document.cost = session.get("cost", UNKNOWN)
        document.time_created = as_known_int(session.get("time_created"))
        document.time_updated = as_known_int(session.get("time_updated"))
        session_id = session.get("id")
        document.session_id = session_id if isinstance(session_id, str) else ""
        model = session.get("model")
        document.model = model if isinstance(model, str) else ""
    elif isinstance(raw.get("session_totals"), dict):
        document.session_totals = normalize_tokens(
            {
                "input": raw["session_totals"].get("uncached_input_tokens", raw["session_totals"].get("input")),
                "cache": {
                    "read": raw["session_totals"].get("cached_input_tokens", raw["session_totals"].get("cache_read")),
                    "write": raw["session_totals"].get("cache_write_tokens", raw["session_totals"].get("cache_write")),
                },
                "output": raw["session_totals"].get("output_tokens", raw["session_totals"].get("output")),
                "reasoning": raw["session_totals"].get("reasoning_tokens", raw["session_totals"].get("reasoning")),
            }
        )
        document.cost = raw["session_totals"].get("recorded_cost_usd", UNKNOWN)
        document.time_created = as_known_int(raw["session_totals"].get("time_created"))
        document.time_updated = as_known_int(raw["session_totals"].get("time_updated"))
    rows = raw.get("usage_messages")
    if isinstance(rows, list):
        document.messages = [_usage_message_from_row(row) for row in rows if isinstance(row, dict)]
    return document


def model_from_usage_document(document: UsageDocument) -> str:
    """Canonicalise the audit's JSON model field, e.g. openai/gpt-6-luna#max."""
    if not document.model:
        return UNKNOWN
    try:
        decoded = json.loads(document.model)
    except json.JSONDecodeError:
        return document.model
    if not isinstance(decoded, dict):
        return document.model
    provider = decoded.get("providerID")
    model_id = decoded.get("id")
    if not isinstance(provider, str) or not isinstance(model_id, str):
        return document.model
    variant = decoded.get("variant")
    suffix = f"#{variant}" if isinstance(variant, str) and variant else ""
    return f"{provider}/{model_id}{suffix}"


# ---------------------------------------------------------------------------
# Aggregation helpers
# ---------------------------------------------------------------------------


def _aggregate_usage(messages: Iterable[UsageMessage]) -> dict[str, Any]:
    items = list(messages)
    totals: dict[str, Any] = {}
    for field_name in USAGE_FIELDS:
        totals[field_name] = sum_known(message.tokens.get(field_name, UNKNOWN) for message in items) if items else 0
    totals["processed_tokens"] = sum_known(processed_tokens(message.tokens) for message in items) if items else 0
    totals["messages"] = len(items)
    totals["messages_with_recorded_usage"] = sum(1 for message in items if usage_is_recorded(message.tokens))
    totals["messages_missing_usage"] = totals["messages"] - totals["messages_with_recorded_usage"]
    return totals


def _aggregate_trace_steps(trace: Trace) -> dict[str, Any]:
    items = trace.steps
    totals: dict[str, Any] = {}
    for field_name in USAGE_FIELDS:
        totals[field_name] = sum_known(step.tokens.get(field_name, UNKNOWN) for step in items) if items else 0
    totals["processed_tokens"] = sum_known(processed_tokens(step.tokens) for step in items) if items else 0
    totals["messages"] = len(items)
    totals["messages_with_recorded_usage"] = sum(1 for step in items if usage_is_recorded(step.tokens))
    totals["messages_missing_usage"] = totals["messages"] - totals["messages_with_recorded_usage"]
    return totals


def _strict_difference(left: Mapping[str, Any], right: Mapping[str, Any]) -> dict[str, Any]:
    result: dict[str, Any] = {}
    for field_name in USAGE_FIELDS:
        a = left.get(field_name, UNKNOWN)
        b = right.get(field_name, UNKNOWN)
        result[field_name] = a - b if is_known(a) and is_known(b) else UNKNOWN
    return result


def _nonnegative(delta: Mapping[str, Any]) -> bool:
    return all(not is_known(value) or value >= 0 for value in delta.values())


# ---------------------------------------------------------------------------
# Calls, outcomes, evidence
# ---------------------------------------------------------------------------


def _outcome_of(call: ToolCall) -> str:
    if call.status != "completed":
        return "error" if call.status == "error" else "unsettled"
    if call.tool in COMPACT_TOOL_NAMES:
        return "reported_empty" if recorded_empty(call.output) else "nonempty"
    if call.tool in FETCH_TOOL_NAMES:
        return "success"
    return "completed"


def call_reconciliation(trace: Trace) -> dict[str, Any]:
    ids = [call.call_id for call in trace.calls]
    known_ids = [call_id for call_id in ids if call_id]
    duplicates = sorted({call_id for call_id in known_ids if known_ids.count(call_id) > 1})
    unsettled = [call.call_id or "<missing-id>" for call in trace.calls if _outcome_of(call) == "unsettled"]
    signatures = {call.signature for call in trace.calls}
    queries = {
        call.signature_value
        for call in trace.calls
        if call.tool in COMPACT_TOOL_NAMES
    }
    fetch_urls = {
        call.signature_value
        for call in trace.calls
        if call.tool in FETCH_TOOL_NAMES
    }
    executed_counts = {"true": 0, "false": 0, "unknown": 0}
    for call in trace.calls:
        if call.provider_executed is True:
            executed_counts["true"] += 1
        elif call.provider_executed is False:
            executed_counts["false"] += 1
        else:
            executed_counts["unknown"] += 1
    by_message: dict[str, dict[str, int]] = {}
    for call in trace.calls:
        row = by_message.setdefault(call.message_id, {})
        row[call.tool] = row.get(call.tool, 0) + 1
    error_types: dict[str, int] = {}
    for call in trace.calls:
        if call.status == "error":
            key = call.error_type or UNKNOWN
            error_types[key] = error_types.get(key, 0) + 1
    return {
        "calls_proposed": len(trace.calls),
        "calls_admitted": UNKNOWN,
        "calls_deferred": UNKNOWN,
        "calls_not_executed": UNKNOWN,
        "calls_executed": UNKNOWN,
        "calls_completed": sum(1 for call in trace.calls if call.status == "completed"),
        "calls_failed": sum(1 for call in trace.calls if call.status == "error"),
        "error_types": error_types,
        "unique_call_ids": len(set(known_ids)),
        "duplicate_call_ids": duplicates,
        "missing_call_ids": len(ids) - len(known_ids),
        "unsettled_call_ids": unsettled,
        "by_tool": trace.calls_by_tool,
        "by_message": by_message,
        "unique_tool_inputs": len(signatures),
        "distinct_literal_queries": len(queries),
        "distinct_fetch_urls": len(fetch_urls),
        "provider_executed_flag": executed_counts,
        "admission_fields_note": (
            "calls_admitted/deferred/not_executed are unknown in a historical trace: "
            "the original run had no admission journal. They are never inferred "
            "from a counterfactual simulation."
        ),
    }


def provider_outcomes(trace: Trace) -> dict[str, Any]:
    """Per-provider recorded outcomes for search calls.

    ``attempts`` is unknown on purpose: the trace records the final provider of
    each call, not the upstream attempt/fallback chain. ``providerCall.executed``
    is counted but is not treated as a network-attempt counter.
    """
    providers: dict[str, dict[str, Any]] = {}
    for call in trace.calls:
        if call.tool not in COMPACT_TOOL_NAMES:
            continue
        row = providers.setdefault(
            call.provider,
            {
                "calls": 0,
                "completed": 0,
                "errors": 0,
                "nonempty": 0,
                "reported_empty": 0,
                "provider_executed_flag": {"true": 0, "false": 0, "unknown": 0},
                "attempts": UNKNOWN,
                "attempt_history_recorded": False,
                "attempt_history_note": (
                    "the JSONL records only the final provider per call; upstream "
                    "attempts and fallbacks were not logged"
                ),
                "outcome_basis": "recorded tool output text",
                "provider_error_reclassification": "not possible offline; raw provider bodies were not retained",
            },
        )
        row["calls"] += 1
        outcome = _outcome_of(call)
        if call.status == "completed":
            row["completed"] += 1
        elif call.status == "error":
            row["errors"] += 1
        if outcome == "nonempty":
            row["nonempty"] += 1
        elif outcome == "reported_empty":
            row["reported_empty"] += 1
        if call.provider_executed is True:
            row["provider_executed_flag"]["true"] += 1
        elif call.provider_executed is False:
            row["provider_executed_flag"]["false"] += 1
        else:
            row["provider_executed_flag"]["unknown"] += 1
    totals = {
        "calls": sum(row["calls"] for row in providers.values()),
        "completed": sum(row["completed"] for row in providers.values()),
        "errors": sum(row["errors"] for row in providers.values()),
        "nonempty": sum(row["nonempty"] for row in providers.values()),
        "reported_empty": sum(row["reported_empty"] for row in providers.values()),
        "provider_attempts": UNKNOWN,
        "provider_attempts_unknown": True,
    }
    return {
        "providers": dict(sorted(providers.items())),
        "totals": totals,
        "provider_attempts_unknown": True,
        "note": (
            "reported_empty is rally's recorded empty text, not proof that the remote "
            "provider returned an empty result set; raw provider bodies are not retained "
            "in the trace"
        ),
    }


def _clean_url(url: str) -> str:
    return url.rstrip(TRAILING_PUNCTUATION)


def urls_in_text(text: str) -> list[str]:
    return [_clean_url(match) for match in URL_RE.findall(text or "")]


def evidence_summary(trace: Trace) -> dict[str, Any]:
    search_calls = [call for call in trace.calls if call.tool in COMPACT_TOOL_NAMES]
    fetch_calls = [call for call in trace.calls if call.tool in FETCH_TOOL_NAMES]
    search_chars = sum(len(call.output) for call in search_calls)
    fetch_chars = sum(len(call.output) for call in fetch_calls)
    search_urls: list[str] = []
    heading_urls: list[str] = []
    for call in search_calls:
        search_urls.extend(urls_in_text(call.output))
        for line in call.output.splitlines():
            stripped = line.strip()
            if stripped.startswith("## ["):
                match = MD_LINK_RE.search(stripped)
                if match:
                    heading_urls.append(_clean_url(match.group(1)))
    distinct_urls = set(search_urls)
    truncated_counts = {"true": 0, "false": 0, "unknown": 0}
    for call in fetch_calls:
        if call.truncated is True:
            truncated_counts["true"] += 1
        elif call.truncated is False:
            truncated_counts["false"] += 1
        else:
            truncated_counts["unknown"] += 1
    search_truncated = {"true": 0, "false": 0, "unknown": 0}
    for call in search_calls:
        if call.truncated is True:
            search_truncated["true"] += 1
        elif call.truncated is False:
            search_truncated["false"] += 1
        else:
            search_truncated["unknown"] += 1
    return {
        "unit": "characters",
        "is_model_tokens": False,
        "search_output_characters": search_chars,
        "fetch_output_characters": fetch_chars,
        "total_output_characters": search_chars + fetch_chars,
        "fetch_success": sum(1 for call in fetch_calls if call.status == "completed"),
        "fetch_error": sum(1 for call in fetch_calls if call.status == "error"),
        "fetch_truncated": truncated_counts["true"],
        "fetch_truncated_flag_counts": truncated_counts,
        "search_truncated_flag_counts": search_truncated,
        "search_hit_url_occurrences": len(search_urls),
        "unique_search_hit_urls": len(distinct_urls),
        "repeated_search_hit_urls": len(search_urls) - len(distinct_urls),
        "search_result_headings": len(heading_urls),
        "unique_search_result_heading_urls": len(set(heading_urls)),
        "note": (
            "character counts of recorded tool output, not raw network bytes, "
            "not unique evidence, and not model tokens"
        ),
    }


# ---------------------------------------------------------------------------
# Usage reconciliation
# ---------------------------------------------------------------------------


def _usage_report(trace: Trace, document: UsageDocument | None) -> dict[str, Any]:
    trace_totals = _aggregate_trace_steps(trace)
    step_finish_ids = {step.message_id for step in trace.steps}
    missing_by_id: dict[str, dict[str, Any]] = {}
    for message_id in trace.step_starts:
        if message_id not in step_finish_ids:
            missing_by_id[message_id] = {
                "message_id": message_id,
                "reason": "step_start without step_finish (failed or retried attempt)",
                "provider_usage": UNKNOWN,
                "treated_as_zero": False,
            }
    for retry in trace.retries:
        if retry.message_id and retry.message_id not in step_finish_ids:
            retry_reason = f"retry event (attempt {retry.attempt}) recorded no usage"
            entry = missing_by_id.get(retry.message_id)
            if entry is None:
                missing_by_id[retry.message_id] = {
                    "message_id": retry.message_id,
                    "reason": retry_reason,
                    "provider_usage": UNKNOWN,
                    "treated_as_zero": False,
                }
            else:
                entry["reason"] = f"{entry['reason']}; {retry_reason}"
    missing: list[dict[str, Any]] = list(missing_by_id.values())
    for step in trace.steps:
        if not usage_is_recorded(step.tokens):
            missing.append(
                {
                    "message_id": step.message_id,
                    "reason": "step_finish without complete token fields",
                    "provider_usage": UNKNOWN,
                    "treated_as_zero": False,
                }
            )
    report: dict[str, Any] = {
        "source": "trace+usage_document" if document else "trace_only",
        "trace_steps": {
            **trace_totals,
            "scope": "recorded step_finish rows only",
            "missing_attempts_included": False,
        },
        "missing_usage": missing,
        "missing_usage_note": "a missing usage row is unknown, not zero",
    }
    if document is None:
        report["usage_document"] = {
            "available": False,
            "reason": "no usage document supplied",
        }
        report["compaction"] = {
            "messages": [],
            "count": UNKNOWN,
            "tokens": {field_name: UNKNOWN for field_name in USAGE_FIELDS},
            "processed_tokens": UNKNOWN,
            "included_in_session_total": UNKNOWN,
            "added_again": False,
            "note": "compaction usage is not present in the JSONL trace; supply an exported usage document",
        }
        report["unattributed_overhead"] = {
            "tokens": {field_name: UNKNOWN for field_name in USAGE_FIELDS},
            "processed_tokens": UNKNOWN,
            "attribution": "unknown: no session totals supplied",
        }
        report["session_totals"] = {field_name: UNKNOWN for field_name in USAGE_FIELDS}
        report["session_processed_tokens"] = UNKNOWN
        report["recorded_cost_usd"] = UNKNOWN
        return report

    itemized = _aggregate_usage(document.messages)
    assistant_messages = [message for message in document.messages if message.kind == "assistant"]
    compaction_messages = [message for message in document.messages if message.kind == "compaction"]
    other_messages = [message for message in document.messages if message.kind not in ("assistant", "compaction")]
    assistant = _aggregate_usage(assistant_messages)
    compaction = _aggregate_usage(compaction_messages)
    other = _aggregate_usage(other_messages)

    overhead = _strict_difference(document.session_totals, itemized)
    session_processed = sum_known(
        document.session_totals[field_name]
        for field_name in ("uncached_input_tokens", "cached_input_tokens", "output_tokens", "reasoning_tokens")
    )
    itemized_processed = itemized["processed_tokens"]

    per_field: dict[str, Any] = {}
    for field_name in USAGE_FIELDS:
        lhs = sum_known(
            [
                trace_totals[field_name],
                compaction[field_name],
                other[field_name],
                overhead[field_name],
            ]
        )
        session_value = document.session_totals[field_name]
        per_field[field_name] = {
            "trace_steps": trace_totals[field_name],
            "compaction": compaction[field_name],
            "other_kinds": other[field_name],
            "unattributed_overhead": overhead[field_name],
            "trace_plus_compaction_plus_other_plus_overhead": lhs,
            "session_total": session_value,
            "balanced": lhs == session_value if is_known(lhs) and is_known(session_value) else UNKNOWN,
        }
    processed_lhs = sum_known(
        [
            trace_totals["processed_tokens"],
            compaction["processed_tokens"],
            other["processed_tokens"],
            overhead["uncached_input_tokens"],
            overhead["cached_input_tokens"],
            overhead["output_tokens"],
            overhead["reasoning_tokens"],
        ]
    )
    all_balanced = all(row["balanced"] is True for row in per_field.values()) and processed_lhs == session_processed
    usage_only = [
        {
            "message_id": message.message_id,
            "kind": message.kind,
            "reason": "present in the usage document but not as a step_finish in the JSONL trace",
        }
        for message in document.messages
        if message.message_id not in step_finish_ids
    ]
    report["usage_document"] = {
        "available": True,
        "path": document.path,
        "session_id": document.session_id or UNKNOWN,
        "session_totals": dict(document.session_totals),
        "session_processed_tokens": session_processed,
        "itemized": itemized,
        "assistant": assistant,
        "other_kinds": other,
        "usage_only_messages": usage_only,
    }
    report["compaction"] = {
        "messages": [message.message_id for message in compaction_messages],
        "count": len(compaction_messages),
        "tokens": {field_name: compaction[field_name] for field_name in USAGE_FIELDS},
        "processed_tokens": compaction["processed_tokens"],
        "included_in_session_total": True,
        "added_again": False,
        "note": (
            "compaction usage is already part of the session totals; it is shown once "
            "as its own bucket and never added on top of the session total"
        ),
    }
    report["unattributed_overhead"] = {
        "tokens": dict(overhead),
        "processed_tokens": sum_known(
            overhead[field_name]
            for field_name in ("uncached_input_tokens", "cached_input_tokens", "output_tokens", "reasoning_tokens")
        ),
        "nonnegative": _nonnegative(overhead),
        "title_overhead": {
            "likely_title_generation": (
                (is_known(overhead["uncached_input_tokens"]) and overhead["uncached_input_tokens"] != 0)
                or (is_known(overhead["output_tokens"]) and overhead["output_tokens"] != 0)
            ),
            "confirmed": False,
            "attribution_note": (
                "session totals exceed the itemized messages; this is consistent with "
                "title generation but is not conclusively attributable from retained records"
            ),
        },
    }
    report["session_totals"] = dict(document.session_totals)
    report["session_processed_tokens"] = session_processed
    report["recorded_cost_usd"] = document.cost
    report["cost_note"] = (
        "a recorded cost of zero does not prove zero monetary or quota consumption; "
        "it only records what rally stored"
    )
    report["reconciliation"] = {
        "per_field": per_field,
        "processed_tokens": {
            "trace_steps": trace_totals["processed_tokens"],
            "compaction": compaction["processed_tokens"],
            "other_kinds": other["processed_tokens"],
            "unattributed_overhead": report["unattributed_overhead"]["processed_tokens"],
            "trace_plus_compaction_plus_other_plus_overhead": processed_lhs,
            "session_total": session_processed,
            "balanced": processed_lhs == session_processed,
        },
        "all_fields_balanced": all_balanced,
        "itemized_processed_tokens": itemized_processed,
        "equation": (
            "trace_steps + compaction + other_kinds + unattributed_overhead == session_total; "
            "compaction is included once, never added again"
        ),
    }
    return report


# ---------------------------------------------------------------------------
# Latency and citations
# ---------------------------------------------------------------------------


def _latency_summary(values: Sequence[Any]) -> dict[str, Any]:
    recorded = [value for value in values if is_known(value)]
    if not recorded:
        return {"count": 0, "p50_ms": UNKNOWN, "max_ms": UNKNOWN, "min_ms": UNKNOWN, "total_ms": UNKNOWN}
    return {
        "count": len(recorded),
        "p50_ms": statistics.median(recorded),
        "max_ms": max(recorded),
        "min_ms": min(recorded),
        "total_ms": sum(recorded),
    }


def latency_report(trace: Trace, document: UsageDocument | None) -> dict[str, Any]:
    per_tool: dict[str, list[Any]] = {}
    per_message: dict[str, list[Any]] = {}
    for call in trace.calls:
        per_tool.setdefault(call.tool, []).append(call.duration_ms)
        per_message.setdefault(call.message_id, []).append(call.duration_ms)
    steps = [
        {"message_id": step.message_id, "wall_ms": step.wall_ms, "reason": step.reason}
        for step in trace.steps
    ]
    batch_wall: dict[str, Any] = {}
    for message_id, durations in per_message.items():
        calls = [call for call in trace.calls if call.message_id == message_id]
        starts = [call.started_ms for call in calls if is_known(call.started_ms)]
        ends = [call.ended_ms for call in calls if is_known(call.ended_ms)]
        batch_wall[message_id] = (
            max(ends) - min(starts) if starts and ends else UNKNOWN
        )
    return {
        "steps": steps,
        "step_wall_ms": _latency_summary([step.wall_ms for step in trace.steps]),
        "tools": {tool: _latency_summary(values) for tool, values in sorted(per_tool.items())},
        "batch_wall_ms": batch_wall,
        "session_wall_ms": document.session_wall_ms if document else UNKNOWN,
        "note": (
            "latencies describe the recorded pipeline only; historical provider latency "
            "is not a comparable task-latency improvement"
        ),
    }


def _extract_links(text: str) -> list[str]:
    seen: list[str] = []
    for match in list(MD_LINK_RE.findall(text)) + urls_in_text(text):
        cleaned = _clean_url(match)
        if cleaned and cleaned not in seen:
            seen.append(cleaned)
    return seen


def citations_report(trace: Trace) -> dict[str, Any]:
    final_text = trace.final_text
    fetched = {
        call.signature_value
        for call in trace.calls
        if call.tool in FETCH_TOOL_NAMES and call.signature_value
    }
    searched: set[str] = set()
    for call in trace.calls:
        if call.tool in COMPACT_TOOL_NAMES:
            searched.update(urls_in_text(call.output))
    links = _extract_links(final_text)
    linked_set = set(links)
    return {
        "final_answer_present": bool(final_text.strip()),
        "final_answer_words": len(final_text.split()) if final_text.strip() else 0,
        "linked_urls": links,
        "linked_url_count": len(links),
        "linked_also_fetched": sorted(linked_set & fetched),
        "linked_also_seen_in_search": sorted((linked_set & searched) - fetched),
        "linked_unverified": sorted(linked_set - fetched - searched),
        "fetched_not_linked": sorted(fetched - linked_set),
        "automatic_check_is_not_quality_approval": True,
        "note": (
            "URL overlap is an automatic cross-check only. It does not prove a citation "
            "supports the claim, an edition is correct, or a negation was preserved."
        ),
    }


# ---------------------------------------------------------------------------
# Run status and task identity
# ---------------------------------------------------------------------------


def run_status(trace: Trace) -> dict[str, Any]:
    reasons: dict[str, int] = {}
    for step in trace.steps:
        reasons[step.reason or "unknown"] = reasons.get(step.reason or "unknown", 0) + 1
    settled = all(_outcome_of(call) != "unsettled" for call in trace.calls)
    stopped = any(step.reason == "stop" for step in trace.steps)
    has_text = bool(trace.final_text.strip())
    if stopped and settled and has_text:
        status = "completed"
    elif trace.steps or trace.calls:
        status = "incomplete"
    else:
        status = "failed"
    return {
        "status": status,
        "completed": status == "completed",
        "step_reasons": dict(sorted(reasons.items())),
        "all_tool_ids_settled": settled,
        "final_text_present": has_text,
        "basis": (
            "completed means a stop step was recorded, every tool id settled, and final "
            "text exists; it is not a quality judgement"
        ),
    }


def retry_summary(trace: Trace) -> list[dict[str, Any]]:
    """Retry events with message text omitted (it can carry credentials or URLs)."""
    return [
        {
            "message_id": retry.message_id,
            "attempt": retry.attempt,
            "error_type": retry.error_type or UNKNOWN,
            "error_message": "omitted",
            "provider_usage": UNKNOWN,
            "timestamp": retry.timestamp,
        }
        for retry in trace.retries
    ]


def task_identity(
    model: str | None,
    prompt_path: str | Path | None,
    agent_path: str | Path | None,
) -> dict[str, Any]:
    resolved_model = model or UNKNOWN
    prompt_sha = sha256_file(prompt_path) if prompt_path else UNKNOWN
    agent_sha = sha256_file(agent_path) if agent_path else UNKNOWN
    missing: list[str] = []
    if resolved_model == UNKNOWN:
        missing.append("model")
    if prompt_sha == UNKNOWN:
        missing.append("prompt_sha256")
    if agent_sha == UNKNOWN:
        missing.append("agent_sha256")
    variant = UNKNOWN
    if isinstance(resolved_model, str) and "#" in resolved_model:
        variant = resolved_model.rsplit("#", 1)[1]
    comparable = not missing and resolved_model == EXPECTED_MODEL
    return {
        "model": resolved_model,
        "expected_model": EXPECTED_MODEL,
        "model_matches_expected": resolved_model == EXPECTED_MODEL,
        "reasoning_variant": variant,
        "prompt_sha256": prompt_sha,
        "agent_sha256": agent_sha,
        "missing_identity_fields": missing,
        "comparable": comparable,
        "note": (
            "comparability requires the same model, reasoning variant, unchanged agent "
            "file and exact prompt; a missing field is unknown, never assumed equal"
        ),
    }


# ---------------------------------------------------------------------------
# Baseline cross-check
# ---------------------------------------------------------------------------


def _baseline_batches(trace: Trace, baseline: Mapping[str, Any]) -> list[dict[str, Any]]:
    batches = baseline.get("batches")
    if not isinstance(batches, list):
        return []
    rows: list[dict[str, Any]] = []
    for batch in batches:
        if not isinstance(batch, dict):
            continue
        message_id = batch.get("message")
        calls = [call for call in trace.calls if call.message_id == message_id]
        tools: dict[str, int] = {}
        for call in calls:
            tools[call.tool] = tools.get(call.tool, 0) + 1
        characters = sum(len(call.output) for call in calls)
        durations = [call.duration_ms for call in calls if is_known(call.duration_ms)]
        starts = [call.started_ms for call in calls if is_known(call.started_ms)]
        ends = [call.ended_ms for call in calls if is_known(call.ended_ms)]
        wall = max(ends) - min(starts) if starts and ends else UNKNOWN
        expected_tools = batch.get("tools") if isinstance(batch.get("tools"), dict) else {}
        expected_latency = batch.get("individual_latency_ms") if isinstance(batch.get("individual_latency_ms"), dict) else {}
        rows.append(
            {
                "message_id": message_id,
                "tools": {
                    "computed": tools,
                    "baseline": expected_tools,
                    "match": tools == expected_tools,
                },
                "characters": {
                    "computed": characters,
                    "baseline": batch.get("characters"),
                    "match": characters == batch.get("characters"),
                },
                "wall_ms": {
                    "computed": wall,
                    "baseline": batch.get("wall_ms"),
                    "match": wall == batch.get("wall_ms"),
                    "definition_dependent": True,
                    "note": "the audit's batch-wall definition is not documented; computed as max(end)-min(start)",
                },
                "p50_ms": {
                    "computed": statistics.median(durations) if durations else UNKNOWN,
                    "baseline": expected_latency.get("p50"),
                    "match": (statistics.median(durations) if durations else UNKNOWN) == expected_latency.get("p50"),
                },
                "max_ms": {
                    "computed": max(durations) if durations else UNKNOWN,
                    "baseline": expected_latency.get("max"),
                    "match": (max(durations) if durations else UNKNOWN) == expected_latency.get("max"),
                },
            }
        )
    return rows


def baseline_cross_check(
    trace: Trace,
    replay: Mapping[str, Any],
    baseline: Mapping[str, Any] | None,
    trace_sha256: str,
) -> dict[str, Any]:
    if not baseline:
        return {"baseline_present": False}
    matches: dict[str, bool] = {}
    definition_dependent: dict[str, Any] = {}

    def compare(name: str, computed: Any, recorded: Any) -> None:
        if recorded is None:
            return
        matches[name] = computed == recorded

    compare("trace_sha256", trace_sha256, baseline.get("trace_sha256"))
    compare("calls", replay["calls"]["calls_proposed"], baseline.get("calls"))
    compare("unique_tool_inputs", replay["calls"]["unique_tool_inputs"], baseline.get("unique_tool_inputs"))
    compare("fetch_success", replay["evidence"]["fetch_success"], baseline.get("fetch_success"))
    compare("fetch_error", replay["evidence"]["fetch_error"], baseline.get("fetch_error"))
    compare("fetch_truncated", replay["evidence"]["fetch_truncated"], baseline.get("fetch_truncated"))
    compare("retrieval_chars", replay["evidence"]["fetch_output_characters"], baseline.get("retrieval_chars"))
    compare("final_answer_words", replay["citations"]["final_answer_words"], baseline.get("final_answer_words"))
    compare("session_wall_ms", replay["latency"]["session_wall_ms"], baseline.get("session_wall_ms"))
    session = baseline.get("session") if isinstance(baseline.get("session"), dict) else {}
    if session:
        usage_keys = ("tokens_input", "tokens_cache_read", "tokens_output", "tokens_reasoning")
        if all(isinstance(session.get(key), int) for key in usage_keys):
            compare(
                "session_processed_tokens",
                replay["usage"]["session_processed_tokens"],
                sum(session[key] for key in usage_keys),
            )
        compare("session_cost", replay["usage"]["recorded_cost_usd"], session.get("cost"))
    recorded_providers = baseline.get("provider_outcomes")
    if isinstance(recorded_providers, dict):
        computed_providers = replay["provider_outcomes"]["providers"]
        for provider, recorded in recorded_providers.items():
            if not isinstance(recorded, dict):
                continue
            computed = computed_providers.get(provider, {})
            for field_name in ("calls", "nonempty", "reported_empty", "reported_errors"):
                recorded_value = recorded.get(field_name)
                if recorded_value is None:
                    continue
                computed_value = computed.get("errors" if field_name == "reported_errors" else field_name, UNKNOWN)
                compare(f"provider_outcomes.{provider}.{field_name}", computed_value, recorded_value)
    compare("compaction_count", replay["usage"]["compaction"]["count"], baseline.get("compaction_count"))
    for baseline_key, name, computed in (
        ("search_hit_occurrences", "search_hit_occurrences", replay["evidence"]["search_hit_url_occurrences"]),
        ("search_hit_occurrences", "search_hit_occurrences.heading_rule", replay["evidence"]["search_result_headings"]),
        ("unique_search_hit_urls", "unique_search_hit_urls", replay["evidence"]["unique_search_hit_urls"]),
        ("repeated_result_urls", "repeated_result_urls", replay["evidence"]["repeated_search_hit_urls"]),
    ):
        if baseline.get(baseline_key) is not None:
            definition_dependent[name] = {
                "computed": computed,
                "baseline": baseline.get(baseline_key),
                "match": computed == baseline.get(baseline_key),
                "note": "the audit's URL-counting rule is not reproduced exactly; a mismatch is reported, not forced",
            }
    batch_rows = _baseline_batches(trace, baseline)
    mismatches = sorted(name for name, matched in matches.items() if not matched)
    return {
        "baseline_present": True,
        "matches": matches,
        "matched_count": sum(1 for value in matches.values() if value),
        "mismatched_count": len(mismatches),
        "mismatches": mismatches,
        "definition_dependent": definition_dependent,
        "batches": batch_rows,
        "note": (
            "a mismatch is retained as a finding; the replay does not tune rules until "
            "the audit numbers agree"
        ),
    }


# ---------------------------------------------------------------------------
# Top-level replay
# ---------------------------------------------------------------------------


def replay(
    trace_path: str | Path,
    usage_path: str | Path | None = None,
    model: str | None = None,
    prompt_path: str | Path | None = None,
    agent_path: str | Path | None = None,
) -> dict[str, Any]:
    trace = load_trace(trace_path)
    document = load_usage_document(usage_path) if usage_path else None
    baseline_raw: Mapping[str, Any] | None = None
    if usage_path:
        raw = json.loads(Path(usage_path).read_text(encoding="utf-8"))
        baseline_raw = raw if isinstance(raw, dict) else None
    resolved_model = model
    if not resolved_model and document is not None:
        from_document = model_from_usage_document(document)
        if from_document != UNKNOWN:
            resolved_model = from_document
    identity = task_identity(resolved_model, prompt_path, agent_path)
    trace_sha = sha256_file(trace_path)
    usage = _usage_report(trace, document)
    report: dict[str, Any] = {
        "schema": SCHEMA,
        "kind": "historical_replay",
        "inputs": {
            "trace": {
                "path": str(trace_path),
                "sha256": trace_sha,
                "events": len(trace.events),
                "event_kinds": dict(sorted(trace.event_kinds.items())),
                "session_ids": trace.session_ids,
            },
            "usage": {
                "path": str(usage_path) if usage_path else UNKNOWN,
                "present": document is not None,
                "sha256": sha256_file(usage_path) if usage_path else UNKNOWN,
            },
            "prompt": {
                "path": str(prompt_path) if prompt_path else UNKNOWN,
                "sha256": identity["prompt_sha256"],
                "content_copied": False,
            },
            "agent": {
                "path": str(agent_path) if agent_path else UNKNOWN,
                "sha256": identity["agent_sha256"],
                "content_copied": False,
            },
        },
        "task_identity": identity,
        "run": run_status(trace),
        "retries": retry_summary(trace),
        "calls": call_reconciliation(trace),
        "provider_outcomes": provider_outcomes(trace),
        "evidence": evidence_summary(trace),
        "usage": usage,
        "latency": latency_report(trace, document),
        "citations": citations_report(trace),
        "admission_simulation": {
            "performed": False,
            "reason": (
                "an admission simulation is a counterfactual, not a completed task; "
                "it can never establish token, latency or quality savings"
            ),
        },
        "limitations": [
            "raw historical provider response bodies were not retained; recorded empties cannot be reclassified",
            "the trace records the final provider per call, not the attempt or fallback chain",
            "character counts are not model tokens",
            "a recorded cost of zero does not prove zero consumption",
            "automatic URL overlap is not citation or answer-quality approval",
            "failed or retried attempts can have no usage row; their provider-side consumption is unknown",
            "the historical prompt and agent file are referenced by hash only and are not copied into this repository",
        ],
    }
    report["baseline_cross_check"] = baseline_cross_check(trace, report, baseline_raw, trace_sha)
    return report
