"""Simple, complex and adversarial research fixtures with a manual-first rubric.

A fixture is a directory under ``fixtures/research`` holding a task, a source
manifest, the source texts and a rubric. Automatic checks are advisory
cross-checks. They are never quality approval: a human scores the manual
rubric, and the tooling always reports ``quality_approval: false``.

The fixtures are synthetic and self-contained. They do not copy the user's
prompt, database or any private transcript.
"""

from __future__ import annotations

import json
import re
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Mapping

from .metrics import sha256_text

FIXTURE_ROOT = Path(__file__).resolve().parent.parent / "fixtures" / "research"
KINDS = ("simple", "complex", "adversarial")
URL_RE = re.compile(r"https?://[^\s)\]\"'<>]+")
RUBRIC_VERSION = "research-rubric.v1"


class FixtureError(ValueError):
    """Raised when a fixture is malformed."""


@dataclass(frozen=True)
class Source:
    id: str
    path: str
    title: str
    edition: str
    url: str | None
    text: str


@dataclass
class Fixture:
    slug: str
    directory: Path
    kind: str
    task: str
    sources: list[Source]
    rubric: dict[str, Any]

    @property
    def source_ids(self) -> list[str]:
        return [source.id for source in self.sources]


def _require_file(path: Path) -> Path:
    if not path.is_file():
        raise FixtureError(f"missing fixture file: {path}")
    return path


def load_fixture(directory: str | Path) -> Fixture:
    root = Path(directory)
    slug = root.name
    task = _require_file(root / "task.md").read_text(encoding="utf-8")
    manifest = json.loads(_require_file(root / "manifest.json").read_text(encoding="utf-8"))
    rubric = json.loads(_require_file(root / "rubric.json").read_text(encoding="utf-8"))
    if not isinstance(manifest, dict) or not isinstance(manifest.get("sources"), list):
        raise FixtureError(f"{root}: manifest.json must contain a sources list")
    kind = rubric.get("kind")
    if kind not in KINDS:
        raise FixtureError(f"{root}: rubric kind must be one of {KINDS}, got {kind!r}")
    sources: list[Source] = []
    seen: set[str] = set()
    for entry in manifest["sources"]:
        if not isinstance(entry, dict):
            raise FixtureError(f"{root}: each source entry must be an object")
        source_id = entry.get("id")
        if not isinstance(source_id, str) or not source_id:
            raise FixtureError(f"{root}: source id missing")
        if source_id in seen:
            raise FixtureError(f"{root}: duplicate source id {source_id!r}")
        seen.add(source_id)
        relative = entry.get("path")
        if not isinstance(relative, str):
            raise FixtureError(f"{root}: source {source_id} has no path")
        text = _require_file(root / relative).read_text(encoding="utf-8")
        sources.append(
            Source(
                id=source_id,
                path=relative,
                title=str(entry.get("title") or ""),
                edition=str(entry.get("edition") or ""),
                url=entry.get("url") if isinstance(entry.get("url"), str) else None,
                text=text,
            )
        )
    manual = rubric.get("manual_rubric")
    if not isinstance(manual, list) or not manual:
        raise FixtureError(f"{root}: rubric needs a non-empty manual_rubric")
    for item in manual:
        if not isinstance(item, dict) or not item.get("id") or not item.get("criterion"):
            raise FixtureError(f"{root}: every manual rubric row needs id and criterion")
    return Fixture(slug=slug, directory=root, kind=kind, task=task, sources=sources, rubric=rubric)


def load_all(root: str | Path = FIXTURE_ROOT) -> list[Fixture]:
    base = Path(root)
    if not base.is_dir():
        return []
    fixtures = [load_fixture(path) for path in sorted(base.iterdir()) if path.is_dir()]
    slugs = [fixture.slug for fixture in fixtures]
    if len(slugs) != len(set(slugs)):
        raise FixtureError(f"{base}: duplicate fixture slugs")
    return fixtures


def _extract_urls(text: str) -> list[str]:
    return [match.rstrip(".,;:!?") for match in URL_RE.findall(text)]


def _contains(haystack: str, needle: str) -> bool:
    return needle.casefold() in haystack.casefold()


def _check(check: Mapping[str, Any], fixture: Fixture, answer: str) -> dict[str, Any]:
    check_id = str(check.get("id") or "unnamed")
    check_type = str(check.get("type") or "")
    values = check.get("values")
    if values is None:
        values = []
    if not isinstance(values, list):
        values = [values]
    row: dict[str, Any] = {
        "id": check_id,
        "type": check_type,
        "advisory_only": True,
        "passed": False,
        "detail": "",
    }
    if check_type == "contains_all":
        missing = [value for value in values if not _contains(answer, str(value))]
        row["passed"] = not missing
        row["detail"] = "missing: " + json.dumps(missing, ensure_ascii=False) if missing else "all required strings present"
    elif check_type == "contains_none":
        found = [value for value in values if _contains(answer, str(value))]
        row["passed"] = not found
        row["detail"] = "found forbidden strings: " + json.dumps(found, ensure_ascii=False) if found else "no forbidden strings found"
    elif check_type == "min_words":
        minimum = int(values[0]) if values else 0
        words = len(answer.split())
        row["passed"] = words >= minimum
        row["detail"] = f"{words} words, minimum {minimum}"
    elif check_type == "max_words":
        maximum = int(values[0]) if values else 0
        words = len(answer.split())
        row["passed"] = words <= maximum
        row["detail"] = f"{words} words, maximum {maximum}"
    elif check_type == "covers_source_ids":
        missing = [value for value in values if f"[{value}]" not in answer]
        row["passed"] = not missing
        row["detail"] = "missing source ids: " + json.dumps(missing) if missing else "all required source ids cited"
    elif check_type == "citations_subset":
        allowed = {source.url for source in fixture.sources if source.url}
        unknown = sorted(set(_extract_urls(answer)) - allowed)
        row["passed"] = not unknown
        row["detail"] = "unsupplied URLs: " + json.dumps(unknown) if unknown else "no unsupplied URLs"
    else:
        row["status"] = "unsupported_check"
        row["detail"] = f"unsupported automatic check type {check_type!r}; treated as not passed"
    return row


def check_answer(fixture: Fixture, answer: str) -> dict[str, Any]:
    """Run advisory automatic checks. Never returns a quality approval."""
    checks = [
        _check(check, fixture, answer)
        for check in fixture.rubric.get("automatic_checks", [])
        if isinstance(check, dict)
    ]
    passed = sum(1 for row in checks if row["passed"])
    return {
        "fixture": fixture.slug,
        "kind": fixture.kind,
        "rubric_version": fixture.rubric.get("rubric_version", RUBRIC_VERSION),
        "answer_sha256": sha256_text(answer),
        "answer_characters": len(answer),
        "automatic_checks": checks,
        "automatic_checks_passed": passed,
        "automatic_checks_total": len(checks),
        "quality_approval": False,
        "manual_quality_approval": "not evaluated",
        "note": (
            "automatic checks are advisory cross-checks, not quality approval; "
            "a human must score the manual rubric against the exact sources"
        ),
        "manual_rubric": fixture.rubric.get("manual_rubric", []),
    }
