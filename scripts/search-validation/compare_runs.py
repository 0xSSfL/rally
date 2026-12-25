#!/usr/bin/env python3
"""Compare two completed run metrics documents.

Efficiency deltas stay blocked unless the runs share the exact model,
reasoning variant, prompt hash and unchanged agent hash, both completed, and a
human quality gate explicitly says the candidate is not worse.

    python3 scripts/search-validation/compare_runs.py \
      --baseline runs/baseline/metrics.json \
      --candidate runs/candidate/metrics.json \
      --quality-gate runs/quality-gate.json \
      --out runs/comparison.json
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from search_validation.compare import CORE_SCORE_KEYS, HISTORICAL_SCORE_KEYS, compare_files  # noqa: E402
from search_validation.metrics import write_json  # noqa: E402


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--baseline", help="baseline metrics JSON")
    parser.add_argument("--candidate", help="candidate metrics JSON")
    parser.add_argument("--quality-gate", help="manual quality gate JSON (see --print-gate-template)")
    parser.add_argument(
        "--score-profile",
        choices=("historical", "core"),
        default="historical",
        help="mandatory score set: historical adds analytical_validity and natural_darija",
    )
    parser.add_argument("--print-gate-template", action="store_true", help="print a blank manual gate and exit")
    parser.add_argument("--out", help="write comparison JSON here instead of stdout")
    args = parser.parse_args(argv)
    if args.print_gate_template:
        from search_validation.compare import quality_gate_template

        json.dump(quality_gate_template(), sys.stdout, indent=2)
        print()
        return 0
    if not args.baseline or not args.candidate:
        parser.error("--baseline and --candidate are required unless --print-gate-template is used")
    required = HISTORICAL_SCORE_KEYS if args.score_profile == "historical" else CORE_SCORE_KEYS
    result = compare_files(args.baseline, args.candidate, args.quality_gate, required_scores=required)
    if args.out:
        write_json(args.out, result)
        print(f"wrote {args.out}")
    else:
        json.dump(result, sys.stdout, ensure_ascii=False, indent=2)
        print()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
