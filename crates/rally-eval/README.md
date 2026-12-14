# rally-eval

A reproducible evaluation framework for rally. It drives the shipped `rally`
binary through its non-interactive `run` path in an isolated HOME/XDG
environment, keeps the verifier outside the agent's workspace, and writes one
attributable result JSON.

This is a development tool. Nothing in the runtime depends on it.

## Quick start

```sh
# from the workspace root, with target/debug/rally built
cargo build -p rally

# validate the pinned dataset and list tasks; no model calls
cargo run -p rally-eval -- --dry-run --dataset crates/rally-eval/datasets/tiny/manifest.json

# deterministic run against the scripted local provider
cargo run -p rally-eval -- --mode mocked \
  --dataset crates/rally-eval/datasets/tiny/manifest.json

# real models: both the flag and a budget file are required
cargo run -p rally-eval -- --mode live --live \
  --budget crates/rally-eval/budgets/example.json \
  --dataset crates/rally-eval/datasets/tiny/manifest.json --task debug-01
```

Results land in `target/rally-eval/<run-id>.json` (and `latest.json`). That
directory is inside the workspace `target/`, which is already ignored; the
crate also ignores `runs/` for anyone who points `--out` there.

## Modes

| Mode | Flag | Model calls | Deterministic |
|---|---|---|---|
| Dry run | `--dry-run` | none | yes |
| Mocked | `--mode mocked` | none (scripted local OpenAI-compatible provider) | yes in outcome (task list, token counts, verdict); not byte-identical (timestamps, run id, mock port differ) |
| Live | `--mode live --live --budget <file>` | real, billed | no |

Live mode refuses to start with only one of `--live` / `--budget`.

## Dataset manifest

JSON, one file per dataset (`datasets/tiny/manifest.json`). Relative paths
resolve against the manifest's directory.

```jsonc
{
  "schema_version": 1,
  "dataset": {"name": "rally-tiny", "version": "0.1.0"},
  "rally": {"repo": "../../../..", "binary": "../../../../target/debug/rally"},
  "model": {
    "provider_id": "eval-mock", "model_id": "mock-1",
    "limit": {"context": 100000, "output": 4096},
    "parameters": {},                       // recorded, not interpreted
    "pricing": {                            // optional; USD per million tokens
      "input": 2.0, "output": 10.0, "cache_read": 0.1, "cache_write": 2.5,
      "provenance": {
        "source_url": "https://platform.openai.com/docs/pricing",
        "route": "OpenAI API, direct",
        "date": "2026-12-12",
        "basis": "api_equivalent"          // or "provider_charged"
      },
      "allow_api_equivalent_estimate": false,
      "tiers": []                          // only tiers the manifest declares
    }
  },
  "tool_permissions": {"auto": true},
  "budget": {"per_task_timeout_s": 180},
  "tasks": [{
    "id": "edit-01",
    "category": "small_code_modification",   // one of the nine categories
    "task_text": "…",
    "fixture": "../../fixtures/edit-01",
    "verify": "verify.sh",                    // inside the fixture, outside the workspace
    "expected": "pass",
    "modes": ["mocked"],
    "mock_script": "mock.json",
    "invocations": [{"message": "…", "extra_args": ["--continue"], "timeout_s": 60}]
  }]
}
```

`RALLY_BIN` (or `--rally-bin`) overrides `rally.binary`.

## Result report

The report refuses to write without the model, rally commit, dataset and
adapter. `rally.checkout_commit` is the checkout's HEAD and `binary_sha256`
identifies the binary itself (a binary can outlive its checkout). Every task
records: the exact task specification with hashes, the fixture and final
workspace digests, each invocation's argv/exit/signal/timeout, token counts
with the prefix/accumulated split, the `rally usage --json` aggregate and a
reconciliation against the pre-run baseline, rally's recorded cost plus an
explicitly labelled estimate, tool-call counts, the verifier's verdict, and a
failure reason when there is no clean verdict.

`rally_recorded_usd` is rally's own cost. The estimate from the manifest price
list never replaces it. When a field cannot be derived it is `null` and named
in `usage.missing`.

## Pricing and cost

The manifest price list is itemised and carries provenance: `source_url`, the
`route` it describes, the `date` it was read, and a `basis` of
`api_equivalent` or `provider_charged`. `estimated_api_equivalent_usd` is the
framework's own arithmetic over measured tokens; it is never the bill.
`rally_recorded_usd` stays a separate field.

- **Cache writes are their own class.** `input` is non-cached input, so
  cache-write tokens are charged at `cache_write` and never again at the input
  price; cache reads use `cache_read`.
- **A missing price is not zero.** If cache tokens were used and the manifest
  declares no price for that direction, the estimate is *unknown* (null with a
  reason), not partially summed.
- **Tiers are opt-in and explicit.** A tier applies above its
  `above_prompt_tokens` and must declare all four multipliers plus its own
  provenance. Nothing is hardcoded: no >272K rule, no Fast/Batch multiplier
  unless a manifest declares the resulting prices.
- **The live gate.** A live run is refused when its basis is `api_equivalent`
  and the detected route is a subscription route (the ChatGPT/Codex backend),
  unless the manifest sets `allow_api_equivalent_estimate: true` - in which
  case the result records that the actual charge is not known. A live run with
  no price list is refused too: its cost reservation would be unknown.
- Each cost record carries `pricing_provenance`, `pricing_basis`,
  `resolved_route` and `cost_kind` (`actual_charge`, `api_equivalent_estimate`
  or `unknown`), so an estimate is never mistaken for a charge.

## Fixtures and isolation

- A fixture holds `repo/` (copied into the scratch workspace), `task.md`, the
  verifier and an optional `mock.json`. Reference solutions are never stored in
  `repo/`.
- The verifier is copied into a separate directory **after** the agent
  finishes, against a copy of the workspace, with its own empty HOME and
  TMPDIR. The agent never has a path to it.
- The verifier is hashed before the run and re-hashed after; if it changed, the
  task is not graded. A task can also mark files `protected` (relative to
  `repo/`): they are hashed before the run, restored into the grading copy if
  the agent changed them, and the task fails regardless of the verifier's exit
  code. Path obscurity is not isolation; the hashes are.
- Each task gets its own HOME and XDG_* roots under the scratch directory
  (`TMPDIR`), which is removed after the run unless `--keep` (or the task
  failed). Credential material (the isolated config copy and, in live mode, the
  copied rally database) is deleted after every task, kept or not; `--keep`
  retains only the workspace, artifacts and verifier output.
- No environment variable values, credentials or raw provider payloads are
  recorded. Captured stdout/stderr are redacted (API keys, cloud keys, GitHub
  tokens, private-key blocks) and bounded before they are written; mock request
  bodies are redacted and truncated too.

## Adapters

`src/adapters.rs` defines the `Adapter` trait. The shipped `StubAdapter` reads
rally's own manifest; `TerminalBenchAdapter` (Harbor) and `SweBenchAdapter`
are stubs that refuse until a dataset on disk is pointed at them. Their
datasets are never vendored.
