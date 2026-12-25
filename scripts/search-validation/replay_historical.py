#!/usr/bin/env python3
"""Replay a historical rally JSONL trace offline and write a metrics report.

Example (no model call, no shell, read-only inputs)::

    python3 scripts/search-validation/replay_historical.py \
      --trace /path/to/session-tmp/luna-retry.jsonl \
      --usage /path/to/audit-output/baseline.json \
      --prompt /path/to/session-tmp/prompt.txt \
      --out /home/user/.cache/rally/tmp/search-validation-replay/metrics.json

The prompt and agent files are hashed, never copied into the report.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from search_validation.historical import replay  # noqa: E402
from search_validation.metrics import write_json  # noqa: E402


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--trace", required=True, help="exported rally JSONL trace")
    parser.add_argument("--usage", help="usage document (audit baseline.json or generic export)")
    parser.add_argument("--model", help="exact model identity, e.g. openai/gpt-6-luna#max")
    parser.add_argument("--prompt", help="exact prompt file; hashed only")
    parser.add_argument("--agent", help="agent markdown file; hashed only")
    parser.add_argument("--out", help="write metrics JSON here instead of stdout")
    parser.add_argument(
        "--fail-on-cross-check-mismatch",
        action="store_true",
        help="exit 1 if the supplied usage document disagrees with the replay",
    )
    args = parser.parse_args(argv)
    report = replay(
        trace_path=args.trace,
        usage_path=args.usage,
        model=args.model,
        prompt_path=args.prompt,
        agent_path=args.agent,
    )
    if args.out:
        write_json(args.out, report)
        print(f"wrote {args.out}")
    else:
        json.dump(report, sys.stdout, ensure_ascii=False, indent=2)
        print()
    if args.fail_on_cross_check_mismatch:
        cross_check = report.get("baseline_cross_check", {})
        if cross_check.get("mismatches"):
            print("cross-check mismatches: " + ", ".join(cross_check["mismatches"]), file=sys.stderr)
            return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
