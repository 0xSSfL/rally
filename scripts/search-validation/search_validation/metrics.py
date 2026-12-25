"""Shared metric names and small, dependency-free helpers.

Rules encoded here:

* A value the source did not record is the string ``"unknown"``. It is never
  coerced to zero, because a missing provider usage row is not zero usage.
* Text lengths are characters. They are never called model tokens.
* ``processed_tokens`` follows the audit definition:
  ``uncached_input + cached_input(cache read) + output + reasoning``.
  ``cache_write`` is reported separately and never silently added, because
  providers differ on whether cache writes are already part of ``input``.
* Compaction usage is a bucket *inside* the session totals. It is never added
  on top of them a second time.
"""

from __future__ import annotations

import hashlib
import json
import re
from pathlib import Path
from typing import Any, Iterable, Mapping

SCHEMA = "search-validation.metrics.v1"
UNKNOWN = "unknown"
EXPECTED_MODEL = "openai/gpt-6-luna#max"

USAGE_FIELDS = (
    "uncached_input_tokens",
    "cached_input_tokens",
    "cache_write_tokens",
    "output_tokens",
    "reasoning_tokens",
)

# Names shared with the execution/config worker (task 2). Keep this tuple in
# sync with the message sent on the team bus and with validation.md.
SHARED_METRIC_NAMES = (
    "calls_proposed",
    "calls_admitted",
    "calls_deferred",
    "calls_not_executed",
    "calls_executed",
    "calls_completed",
    "calls_failed",
    "provider_attempts",
    "provider_attempts_unknown",
    "peak_in_flight",
    "inline_evidence_bytes",
    "stored_evidence_bytes",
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
    "recorded_cost_usd",
    "session_wall_ms",
    "step_wall_ms",
    "tool_latency_ms",
)

EMPTY_MARKERS = (
    "No search results found.",
    "No results found",
)


def is_known(value: Any) -> bool:
    """True only for a recorded non-negative integer (bools excluded)."""
    return isinstance(value, int) and not isinstance(value, bool) and value >= 0


def as_known_int(value: Any) -> Any:
    """Return a recorded integer or ``UNKNOWN``; never guess from strings."""
    if is_known(value):
        return value
    return UNKNOWN


def add_known(left: Any, right: Any) -> Any:
    if is_known(left) and is_known(right):
        return left + right
    return UNKNOWN


def sum_known(values: Iterable[Any]) -> Any:
    """Strict sum: one unknown value makes the total unknown."""
    total = 0
    for value in values:
        if not is_known(value):
            return UNKNOWN
        total += value
    return total


def sum_recorded(values: Iterable[Any]) -> int:
    """Sum only recorded values; pair it with a count of the missing ones."""
    return sum(value for value in values if is_known(value))


def known_count(values: Iterable[Any]) -> int:
    return sum(1 for value in values if is_known(value))


def unknown_count(values: Iterable[Any]) -> int:
    return sum(1 for value in values if not is_known(value))


def normalize_tokens(tokens: Any) -> dict[str, Any]:
    """Map a rally usage object to the shared usage field names.

    Missing fields stay ``UNKNOWN``. An absent ``tokens`` object yields all
    unknown fields rather than zeros.
    """
    if not isinstance(tokens, Mapping):
        return {field: UNKNOWN for field in USAGE_FIELDS}
    cache = tokens.get("cache")
    if not isinstance(cache, Mapping):
        cache = {}
    return {
        "uncached_input_tokens": as_known_int(tokens.get("input")),
        "cached_input_tokens": as_known_int(cache.get("read")),
        "cache_write_tokens": as_known_int(cache.get("write")),
        "output_tokens": as_known_int(tokens.get("output")),
        "reasoning_tokens": as_known_int(tokens.get("reasoning")),
    }


def processed_tokens(usage: Mapping[str, Any]) -> Any:
    """Audit-compatible processed total; unknown if any component is unknown."""
    return sum_known(
        usage.get(field, UNKNOWN)
        for field in (
            "uncached_input_tokens",
            "cached_input_tokens",
            "output_tokens",
            "reasoning_tokens",
        )
    )


def usage_is_recorded(usage: Mapping[str, Any]) -> bool:
    return all(is_known(usage.get(field)) for field in USAGE_FIELDS)


def recorded_empty(output: Any) -> bool:
    """Whether the recorded search text is an empty-search rendering.

    This is a statement about the text rally recorded, not about the remote
    provider's real outcome. The audit's Firecrawl bodies were not retained,
    so an offline replay must never reclassify them as genuine empty or error.
    """
    if not isinstance(output, str):
        return True
    stripped = output.strip()
    if not stripped:
        return True
    return any(stripped.startswith(marker) for marker in EMPTY_MARKERS)


def sha256_text(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def sha256_file(path: str | Path, chunk_size: int = 1 << 20) -> str:
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(chunk_size), b""):
            digest.update(chunk)
    return digest.hexdigest()


def redact(text: str, secrets: Iterable[str]) -> str:
    """Replace known secret values, longest first, with ``[REDACTED]``."""
    if not isinstance(text, str):
        return text
    unique = sorted({secret for secret in secrets if isinstance(secret, str) and secret}, key=len, reverse=True)
    result = text
    for secret in unique:
        result = result.replace(secret, "[REDACTED]")
    return result


_URL_USERINFO = re.compile(r"(?P<scheme>https?://)(?P<userinfo>[^/@\s]+)@")


def redact_url_credentials(text: str) -> str:
    """Strip ``user:password@`` userinfo from URLs inside free-form errors."""
    if not isinstance(text, str):
        return text
    return _URL_USERINFO.sub(lambda match: f"{match.group('scheme')}[REDACTED]@", text)


def write_json(path: str | Path, payload: Any) -> Path:
    """Write deterministic, human-readable JSON and return the path."""
    target = Path(path)
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(json.dumps(payload, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    return target


def read_json(path: str | Path) -> Any:
    return json.loads(Path(path).read_text(encoding="utf-8"))
