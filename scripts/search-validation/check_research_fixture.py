#!/usr/bin/env python3
"""Validate the research fixtures and optionally run their advisory checks.

    python3 scripts/search-validation/check_research_fixture.py --all
    python3 scripts/search-validation/check_research_fixture.py \
      --fixture scripts/search-validation/fixtures/research/simple-quoted-negation \
      --answer /path/to/answer.md

The result always has ``quality_approval: false``: only a human can approve
quality against the manual rubric.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from search_validation.metrics import write_json  # noqa: E402
from search_validation.rubric import FIXTURE_ROOT, check_answer, load_all, load_fixture  # noqa: E402


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    selection = parser.add_mutually_exclusive_group(required=True)
    selection.add_argument("--fixture", help="one fixture directory")
    selection.add_argument("--all", action="store_true", help="validate every fixture")
    parser.add_argument("--answer", help="answer text file to check (single fixture only)")
    parser.add_argument("--out", help="write JSON here instead of stdout")
    args = parser.parse_args(argv)
    if args.all:
        if args.answer:
            parser.error("--answer requires --fixture, not --all")
        fixtures = load_all()
        summary = [
            {
                "slug": fixture.slug,
                "kind": fixture.kind,
                "sources": fixture.source_ids,
                "manual_rubric_rows": len(fixture.rubric.get("manual_rubric", [])),
                "automatic_checks": len(fixture.rubric.get("automatic_checks", [])),
            }
            for fixture in fixtures
        ]
        payload = {
            "fixture_root": str(FIXTURE_ROOT),
            "fixture_count": len(summary),
            "fixtures": summary,
            "quality_approval": False,
        }
    else:
        fixture = load_fixture(args.fixture)
        if not args.answer:
            payload = {
                "fixture": fixture.slug,
                "kind": fixture.kind,
                "task": fixture.task,
                "sources": fixture.source_ids,
                "manual_rubric": fixture.rubric.get("manual_rubric", []),
                "automatic_checks": fixture.rubric.get("automatic_checks", []),
                "quality_approval": False,
                "note": "supply --answer to run the advisory automatic checks",
            }
        else:
            answer = Path(args.answer).read_text(encoding="utf-8")
            payload = check_answer(fixture, answer)
    if args.out:
        write_json(args.out, payload)
        print(f"wrote {args.out}")
    else:
        json.dump(payload, sys.stdout, ensure_ascii=False, indent=2)
        print()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
