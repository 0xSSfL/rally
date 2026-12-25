# Search-pipeline validation tooling

Standalone, dependency-free Python (3.10+) for the search-pipeline reliability
work. Nothing here imports rally code or touches rally's production storage.

| File | Purpose |
|---|---|
| `replay_historical.py` | Offline replay/reconciliation of an exported JSONL trace |
| `compare_runs.py` | Compare two completed run metrics behind a manual quality gate |
| `run_comparison.py` | Opt-in, sandboxed baseline/candidate live orchestration (refuses without `--allow-live`) |
| `check_research_fixture.py` | Validate research fixtures and run advisory automatic checks |
| `search_validation/` | The implementation modules |
| `fixtures/research/` | Simple, complex and adversarial research fixtures with manual rubrics |
| `tests/` | `unittest` suites over synthetic fixtures |

## Rules encoded by the tooling

- A missing usage value is `"unknown"`, never zero.
- Text lengths are characters, never model tokens.
- `processed_tokens = uncached_input + cached_input + output + reasoning`.
  Compaction is a bucket inside the session totals and is never added again.
- Provider attempts are unknown unless the run logged them; the historical
  trace records only the final provider per call.
- Automatic URL/citation checks are not quality approval. A human scores the
  manual rubric.
- A delta is descriptive only: same model, reasoning variant, exact prompt and
  unchanged agent file are required, and even then it is not statistical
  significance.
- An admission simulation is never reported as an efficiency result.

## Run the tests

From the repository root:

```sh
PYTHONPATH=scripts/search-validation python3 -m unittest discover -s scripts/search-validation/tests -v
```

## Replay the historical trace

```sh
python3 scripts/search-validation/replay_historical.py \
  --trace /path/to/session-tmp/luna-retry.jsonl \
  --usage /path/to/audit-output/baseline.json \
  --prompt /path/to/session-tmp/prompt.txt \
  --out /home/user/.cache/rally/tmp/search-validation-replay/metrics.json
```

The prompt and agent files are hashed, never copied into the report.

## Validate the research fixtures

```sh
python3 scripts/search-validation/check_research_fixture.py --all
python3 scripts/search-validation/check_research_fixture.py \
  --fixture scripts/search-validation/fixtures/research/simple-quoted-negation \
  --answer /path/to/answer.md
```

## Live comparison (only when explicitly run)

`run_comparison.py` requires `--allow-live`, bubblewrap, an exact model string
(`openai/gpt-6-luna#max`), the exact prompt hash and an unchanged agent hash.
On shared networking it also requires a verified no-model egress probe; live
execution is disabled by default because a read-only filesystem does not block
network access to a local service. Each run gets its own HOME/XDG/database/
output directory; the host filesystem is read-only except the harness-owned
run root, and the run-local config is re-bound read-only. See
the design notes for the exact command and
the full safety model.
