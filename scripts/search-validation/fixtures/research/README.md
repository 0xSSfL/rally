# Research fixtures

Synthetic, self-contained research tasks. None copies the user's prompt,
database, transcript or a real provider response body.

Each fixture directory contains:

| File | Meaning |
|---|---|
| `task.md` | The question given to the researcher |
| `manifest.json` | Source list: `id`, `path`, `title`, optional `edition`/`url` |
| `sources/*.md` | The source texts, addressed by source id |
| `rubric.json` | Weighted manual rubric plus advisory automatic checks |

`rubric.json` shape:

```json
{
  "fixture": "slug",
  "kind": "simple | complex | adversarial",
  "rubric_version": "research-rubric.v1",
  "manual_rubric": [
    {"id": "criterion_id", "weight": 3, "criterion": "...", "anchors": {"0": "...", "2": "...", "4": "..."}}
  ],
  "automatic_checks": [
    {"id": "check_id", "type": "contains_all", "values": ["..."]}
  ],
  "quality_gate": {"manual_review_required": true, "automatic_checks_are_not_approval": true}
}
```

Supported automatic check types: `contains_all`, `contains_none`, `min_words`,
`max_words`, `covers_source_ids`, `citations_subset`. Anything else is reported
as `unsupported_check` and never passes.

Automatic checks are advisory cross-checks. They can pass on a wrong answer
(for example by quoting a negation while still inverting it), so
`check_answer` always reports `quality_approval: false`. Only a human scoring
the manual rubric can approve quality.

Validate and check:

```sh
python3 scripts/search-validation/check_research_fixture.py --all
python3 scripts/search-validation/check_research_fixture.py \
  --fixture scripts/search-validation/fixtures/research/simple-quoted-negation \
  --answer /path/to/answer.md
```
