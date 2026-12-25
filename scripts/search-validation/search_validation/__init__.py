"""Standalone validation tooling for the search-pipeline reliability work.

Nothing in this package imports rally code or touches rally's production
storage. It reads an exported JSONL trace, an exported usage document, or
run-local files inside a harness-owned directory.
"""

SCHEMA = "search-validation.metrics.v1"
