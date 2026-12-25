"""Tests for shared metric helpers.

Run after team closure with::

    PYTHONPATH=scripts/search-validation python3 -m unittest discover -s scripts/search-validation/tests -v
"""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from search_validation.metrics import (  # noqa: E402
    UNKNOWN,
    USAGE_FIELDS,
    as_known_int,
    normalize_tokens,
    processed_tokens,
    recorded_empty,
    redact,
    redact_url_credentials,
    sha256_text,
    sum_known,
    sum_recorded,
)


class TokenNormalizationTests(unittest.TestCase):
    def test_missing_tokens_are_unknown_not_zero(self) -> None:
        usage = normalize_tokens(None)
        for field_name in USAGE_FIELDS:
            self.assertEqual(usage[field_name], UNKNOWN)
        self.assertEqual(processed_tokens(usage), UNKNOWN)

    def test_partial_tokens_stay_unknown(self) -> None:
        usage = normalize_tokens({"input": 10})
        self.assertEqual(usage["uncached_input_tokens"], 10)
        self.assertEqual(usage["output_tokens"], UNKNOWN)
        self.assertEqual(processed_tokens(usage), UNKNOWN)

    def test_recorded_tokens(self) -> None:
        usage = normalize_tokens(
            {"input": 10, "output": 5, "reasoning": 2, "cache": {"read": 3, "write": 1}}
        )
        self.assertEqual(
            usage,
            {
                "uncached_input_tokens": 10,
                "cached_input_tokens": 3,
                "cache_write_tokens": 1,
                "output_tokens": 5,
                "reasoning_tokens": 2,
            },
        )
        # processed = uncached + cache read + output + reasoning; cache write is separate
        self.assertEqual(processed_tokens(usage), 20)

    def test_bool_is_not_a_token_count(self) -> None:
        self.assertEqual(as_known_int(True), UNKNOWN)
        self.assertEqual(as_known_int(False), UNKNOWN)
        self.assertEqual(as_known_int(-1), UNKNOWN)
        self.assertEqual(as_known_int(7), 7)


class SumTests(unittest.TestCase):
    def test_sum_known_is_strict(self) -> None:
        self.assertEqual(sum_known([1, 2, 3]), 6)
        self.assertEqual(sum_known([1, UNKNOWN, 3]), UNKNOWN)
        self.assertEqual(sum_known([]), 0)

    def test_sum_recorded_reports_only_recorded(self) -> None:
        self.assertEqual(sum_recorded([1, UNKNOWN, 3]), 4)


class EmptyDispositionTests(unittest.TestCase):
    def test_empty_markers(self) -> None:
        self.assertTrue(recorded_empty(""))
        self.assertTrue(recorded_empty("   \n"))
        self.assertTrue(recorded_empty("No search results found. Please try a different query."))
        self.assertTrue(recorded_empty("No results found"))
        self.assertFalse(recorded_empty("## [Title](https://example.org)"))
        # A non-string is an absent record, not a successful empty search.
        self.assertTrue(recorded_empty(None))


class RedactionTests(unittest.TestCase):
    def test_longest_secret_first(self) -> None:
        self.assertEqual(redact("key sk-1 and sk-10", ["sk-1", "sk-10"]), "key [REDACTED] and [REDACTED]")

    def test_empty_secrets_ignored(self) -> None:
        self.assertEqual(redact("plain", ["", None]), "plain")  # type: ignore[list-item]

    def test_url_userinfo(self) -> None:
        self.assertEqual(
            redact_url_credentials("403 GET https://user:secret@example.org/x"),
            "403 GET https://[REDACTED]@example.org/x",
        )


class HashTests(unittest.TestCase):
    def test_sha256_text_known_vector(self) -> None:
        self.assertEqual(
            sha256_text("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        )


if __name__ == "__main__":
    unittest.main()
