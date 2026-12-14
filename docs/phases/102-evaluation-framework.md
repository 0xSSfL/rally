# Phase 102 — Evaluation framework (`rally-eval`)

- **Status:** implemented as a development crate, verified with unit/integration
  tests and one deterministic mocked-provider run; live-model runs were **not**
  run (they need the owner's approval and a budget).
- **Date:** 2026-12-10
- **Worktree:** `wt/harness-optimization`, branch `feat/harness-optimization`
- **Plan entry:** HO-39 in `plan/harness-optimization/optimization-workstreams.md`;
  L8 (`H-EV1`–`H-EV6`) in `plan/harness-optimization/target-architecture.md`;
  methodology in `plan/harness-optimization/benchmark-and-evaluation.md`.
- **No runtime crate was modified.** The crate is a new workspace member
  (`crates/rally-eval`), picked up by the existing `members = ["crates/*"]`.

## What was built

`crates/rally-eval` is a development binary + library that drives the shipped
`rally` binary through its non-interactive path (`rally run --standalone
--format json --auto`) in an isolated HOME/XDG environment. It does not link
any runtime crate: the evaluated artifact is the real binary, so a result is
always a **model + rally** pair.

It implements the smallest useful framework:

1. **A pinned dataset manifest** (JSON): dataset name/version, rally repo and
   binary, model pin with limits/parameters/optional price list, tool
   permissions, budget, and per-task specifications (id, category, task text,
   fixture, verifier, timeout, expected outcome, modes, mock script,
   invocations).
2. **A runner**: copies the fixture's `repo/` into a scratch workspace, runs
   rally with a cleared environment (only HOME/XDG/TMPDIR/PATH/SHELL/TERM and
   the explicit `RALLY_DISABLE_MODELS_FETCH=1` in mocked mode), captures
   stdout/stderr/exit/signal/timeout, then runs the task's verifier **outside**
   the workspace.
3. **A result report** that refuses to be written without model, rally
   commit, dataset and adapter identity, and otherwise records every required
   field (see the schema table below).
4. **Three modes**: `--dry-run`, `--mode mocked` (scripted local
   OpenAI-compatible provider), `--mode live --live --budget <file>`.
5. **Accounting from rally's own records**: `rally run --format json`
   `step_finish` events (tokens, cost, prefix vs accumulated split) reconciled
   against `rally usage --json` over the isolated database. No second
   accounting path.
6. **Secret hygiene**: no environment values, headers or credentials are
   recorded; mock request bodies are redacted and truncated; config files are
   recorded by hash only.
7. **Nine fixtures**, one per required category, each with `task.md`, a tiny
   synthetic repo and `verify.sh`; five also carry a `mock.json` script.
8. **Verifier isolation by construction** (below).
9. **An adapter contract** (`Adapter` trait) with the shipped `StubAdapter`
   and refusing `TerminalBenchAdapter` / `SweBenchAdapter` stubs, plus
   contract tests.
10. **Review hardening:** protected task files are restored before grading and
    a modification fails the task; the verifier is copied, then hashed, then
    compared, and a changed one is never executed; fixtures are pinned by hash;
    the usage report is reconciled as a pre/post delta; captured streams are
    redacted and bounded; the isolated HOME is deleted by a `Drop` guard on
    every exit path; no credential-specific environment variable is passed;
    the budget is checked and charged per invocation, with bounded concurrency
    and a documented soft-cap granularity.

## Crate layout

```
crates/rally-eval/
  Cargo.toml
  README.md
  .gitignore                 # /runs/
  budgets/example.json       # live-mode budget template
  datasets/tiny/manifest.json
  datasets/tamper/manifest.json
  fixtures/<category>-NN/{task.md,repo/,verify.sh,mock.json?}
  src/
    lib.rs                   # module tree, boundaries
    main.rs                  # tokio entry
    cli.rs                   # clap args, mode resolution, live gate
    manifest.rs              # pinned manifest types, path resolution, validation
    result.rs                # result schema, required-identity refusal
    runner.rs                # isolated execution, invocation loop, verifier, assembly
    mock.rs                  # scripted OpenAI-compatible provider (axum)
    accounting.rs            # JSONL parsing, prefix/accumulated split, reconciliation
    adapters.rs              # Adapter trait + stub + benchmark stubs + contract
    budget.rs                # live budget file and tracker
    redact.rs                # key-shaped string redaction
    scratch.rs               # scratch dirs, fixture copy, content hashing
  tests/
    adapters.rs              # adapter contract, nine categories, both modes
    mocked_run.rs            # end-to-end run against the real binary (skips if absent)
    report_schema.rs         # golden report schema
    golden/result.json       # a normalised mocked-run report
```

## Manifest schema (v1)

Top level: `schema_version`, `dataset {name, version}`, `rally {repo,
binary, extra_args}`, `model {provider_id, model_id, variant, limit
{context, output}, parameters, pricing {input, output, cache_read,
cache_write, source}}`, `tool_permissions {auto, agent, allowed_tools}`,
`budget {per_task_timeout_s, max_total_wall_clock_s}`, `tasks[]`.

Each task: `id`, `category`, `task_text`, `fixture`, `verify`, `timeout_s`,
`expected` (`pass|fail|timeout|interrupted`), `modes` (`mocked|live`),
`mock_script`, `invocations[] {message, extra_args, timeout_s}`. The `{session}`
placeholder in `extra_args` is replaced with the first session id the task
created.

Relative paths resolve against the manifest directory. Validation rejects:
duplicate ids, ids unsafe as directory names, missing fixture/`repo/`/verifier,
a mocked task without a script, empty invocations or messages, and zero
timeouts.

## Result schema (v1)

`EvalResult { schema_version, run: RunIdentity, tasks: TaskResult[], summary }`.

`RunIdentity` carries: run id and timestamps; mode; adapter name+version;
rally binary path, SHA-256, `--version` line, git commit, dirty flag and repo;
dataset name/version/manifest hash; model provider/model/variant; model
parameters; tool permissions; context configuration (model pin, context and
output limits, config-file hashes, environment variable **names**); execution
record (non-interactive, standalone, argv template, concurrency); budget; notes.

Each `TaskResult` carries: the exact task specification with text hash, fixture
hash, verifier name, expected outcome, timeout and invocation hashes; the
fixture and final-workspace digest with file count; every invocation's argv,
exit, signal, timeout flag, duration and stdout hash; `UsageRecord` (requests,
token counts, prefix/accumulated prompt split with its derivation, the raw
`rally usage --json` aggregate, a reconciliation with deltas and a note, and a
named `missing` list); `CostRecord` (rally's recorded cost plus an explicitly
labelled estimate from the manifest price list); per-tool call counts; the
independent `VerificationRecord` (command, exit, verdict, expected, match,
tails); a `failure` reason; and the outcome.

`EvalResult::write` refuses when `adapter.name/version`, `rally.commit`,
`rally.binary_sha256`, `dataset.name/version` or `model.provider_id/model_id`
is empty or `unknown`.

## Modes

| Mode | Gate | What runs |
|---|---|---|
| `--dry-run` | none | manifest validation, fixture/verifier/mock existence, task listing; no model calls, no scratch dirs |
| `--mode mocked` | none | scripted local provider; deterministic accounting/lifecycle |
| `--mode live` | `--live` **and** `--budget` | real models; refuses with only one of the two |

Live mode copies the user's rally config into the isolated HOME and the rally
database to a separate `credentials/` directory (pointed at with `RALLY_DB`),
never writes back, and is charged against the budget tracker (tokens, USD,
wall clock) after **every invocation**, not only between tasks. `max_concurrency`
is honoured with a bounded concurrent task loop (default 1, since a budget is
required to ask for more). Remaining tasks are skipped once a limit is reached,
and an in-flight task stops at its next invocation boundary.

## Fixtures

One per required category:

| # | Fixture | Category | Mode | Verifier |
|---|---|---|---|---|
| 1 | `exploration-01` | repository exploration | mocked | stdout names `src/greeter.sh` |
| 2 | `edit-01` | small code modification | mocked | `sh test.sh` |
| 3 | `multi-file-01` | multi-file implementation | mocked | `sh app.sh` prints `HELLO, WORLD!` |
| 4 | `debug-01` | debugging / test repair | live | `sh test.sh` |
| 5 | `review-01` | independent code review | live | review names the file and the off-by-one, no invented defect |
| 6 | `long-context-01` | long-context execution | live | `answer.txt` holds the entry's amount |
| 7 | `recovery-01` | session recovery | mocked | marker persisted, recalled, and the second request carries the first run's assistant text |
| 8 | `team-01` | multi-agent collaboration | live | `sh test_all.sh` |
| 9 | `retry-01` | retry / provider failure handling | mocked | exit 0, recovered answer, ≥ 2 scripted requests |

The mocked fixtures cover accounting (every run records usage) and lifecycle
(session continuation, provider retry) deterministically. Live fixtures are
prepared but not run.

## Verifier isolation

- The verifier lives in the fixture directory, never in `repo/`, so it is
  never copied into the workspace.
- It is staged only **after** the agent's invocations finish, into
  `task_dir/verify/`, against a **copy** of the workspace
  (`verify/workspace`), with its own empty HOME and TMPDIR.
- It receives only `WORKSPACE`, `ARTIFACTS` (redacted stdout/stderr/invocation/
  mock logs), `EVAL_TASK_ID` and `EVAL_EXIT_CODES`; it does not inherit the
  agent's environment or the mock provider.
- The verifier is hashed before the run. After the agent finishes it is copied
  into the grading directory **first**, and the copy is hashed and compared: a
  changed verifier is never executed and the task is an error. Path obscurity
  is not isolation. The changed-verifier branch has a unit test.
- Task files listed under `protected` (relative to `repo/`) are hashed before
  the run; if the agent changed one, the pristine fixture copy replaces it in
  the grading copy and the task fails whatever the verifier returns. "Do not
  edit test.sh" is therefore enforced, not only prompted.
- Each fixture can be pinned by SHA-256 in the manifest (`fixture_sha256`); a
  changed fixture refuses the dataset instead of being adopted as the new
  original. Every shipped task pins its fixture.
- The isolated HOME (config and, in live mode, the credential database copy)
  is removed by a `Drop` guard on every exit path, including framework errors;
  `--keep` retains only workspace, artifacts and verifier output.
- No credential-specific environment variable is passed to the child: it sees
  only HOME/XDG_*/TMPDIR/PATH/SHELL/TERM/NO_COLOR (plus
  `RALLY_DISABLE_MODELS_FETCH` in mocked mode), and the full set is recorded in
  the result. Residual: the agent runs as the same user, so credential material
  in its isolated HOME is readable while the run is active; a broker would need
  runtime changes outside this crate.
- No reference solution is stored anywhere in `repo/` or the manifest.

Confirmed against code and tests:

| Isolation property | Code | Test |
|---|---|---|
| Agent cannot change verification criteria | protected hashes, restore, forced fail; verifier copied then hashed | `a_tampered_protected_file_fails_the_task`, `a_changed_verifier_is_not_executed` |
| Agent cannot access reference solutions | only `repo/` is copied; the verifier is staged after the run | `the_workspace_copy_contains_no_verifier_or_solution_material` |
| Per-task environment; cleanup of task-owned paths only | `Isolated`, `TaskGuard` | `the_task_guard_removes_only_task_owned_paths` |
| Credentials not retained; Drop guard on every exit path | `TaskGuard`, redaction | `a_framework_error_still_removes_the_isolated_home`, redaction tests |
| Mocked and live reports are distinguishable | `run.mode` | `run_modes_serialize_distinctly`, mocked-run assertion |
| Failed tasks stay in expenditure accounting | `Summary::from_rows` | `failed_tasks_stay_in_the_totals` |

Residuals, stated rather than hidden: the agent runs as the same user
with shell access, so credential material and fixture files on the machine
are readable **while** the run is active (a broker or OS sandbox would need
runtime changes outside this crate); isolation here means nothing secret is
kept after the run, nothing is recorded in artifacts, and the verifier is
never inside the workspace.

## Adapter contract

`Adapter { name, version, tasks(source) }` with `AdapterSource::LocalManifest`
or `ExternalDataset`. `check_contract` asserts a stable non-empty name and
version, a deterministic task list for the same pin, unique ids and valid
tasks. `TerminalBenchAdapter` and `SweBenchAdapter` return `NotConfigured`
until a dataset already on disk is mapped; their datasets are never vendored.

## Live budget enforcement

The budget is a **conservative cap**, not a guaranteed monetary ceiling.

- **Reservation per invocation** (`Reservation::for_model`):
  `context + 2 × output + 16,000` tokens, from the manifest's pinned model
  limits. The prompt can fill the window; completion is visible output plus
  hidden reasoning (worst case as large again); 16,000 covers auxiliary
  requests (title, a possible compaction) that the runner cannot observe from
  outside the rally process.
- **Cost reservation** uses the manifest price list: prompt + auxiliary at the
  input price, completion at the output price (cache prices ignored, the worst
  case). With no price list the cost is **unknown**, and unknown is never
  treated as zero: the invocation is refused.
- **Available budget** is limits minus spend *and* minus reservations already
  in flight, so concurrent workers stack their reservations.
- **Stop rule:** before each invocation, reserve; if
  `spent + reserved + reservation` exceeds any of tokens, cost or wall clock,
  the invocation is not scheduled, the task ends `interrupted` with the reason,
  and the run stops scheduling further tasks.
- **Output limits:** the reservation uses the manifest's provider output limit,
  and the manifest is refused when `output > context`.

Overspend that remains possible: a provider can bill more than the reserved
worst case (price changes, unseen reasoning, retries inside one invocation
beyond the auxiliary reserve), and a request already in flight cannot be
recalled. The result's budget snapshot records the reservation state and says
this explicitly.

## Deterministic vs live

- **Deterministic in outcome:** manifest task list and hashes; mocked-provider
  runs (fixed script, fixed usage per reply, no network, isolated home) produce
  the same verdicts and token counts; the accounting parser and reconciliation
  on recorded events; redaction.
- **Not deterministic:** anything with a live model (retries, tool choices,
  output, cost), the wall-clock/duration fields of any run, and the byte-level
  output of even a mocked run (timestamps, run id, mock port).

## Verification

Executed in this worktree on 2026-12-10, with the rally binary built from this
checkout (`cargo build -p rally`; `target/debug/rally`):

| Command | Result |
|---|---|
| `TMPDIR=/var/tmp/rally-tmp cargo check -p rally-eval --all-targets` | compiles, no errors |
| `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-eval` | **40** unit tests + **4** adapter contract tests + **4** mocked-run tests + **2** golden report-schema tests passed, 0 failed (verbatim below) |
| `TMPDIR=/var/tmp/rally-tmp cargo run -q -p rally-eval -- --dry-run --dataset crates/rally-eval/datasets/tiny/manifest.json` | 9 tasks listed; every fixture, verifier and mock script present; no model calls |
| `TMPDIR=/var/tmp/rally-tmp cargo run -q -p rally-eval -- --mode mocked --dataset crates/rally-eval/datasets/tiny/manifest.json` | 5 run (all `pass`), 4 skipped (live-only), matched 5/5, 1,390 tokens, reconciliation `exact` on every task, recorded cost $0.0000 (the mock model has no price) |
| `cargo fmt -p rally-eval -- --check` | clean. (The workspace as a whole is not rustfmt-clean today, e.g. `rally-git` fails the same check, so this is not a repo-wide gate.) |

Verbatim test summary:

```
     Running unittests src/lib.rs
test result: ok. 40 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s
     Running unittests src/main.rs
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
     Running tests/adapters.rs
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s
     Running tests/mocked_run.rs
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 24.06s
     Running tests/report_schema.rs
test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s
exit: 0
```

The mocked-run tests cover the accounting fixtures (edit, multi-file; the CLI
run also covers exploration), the lifecycle fixtures (session recovery across
`--continue`, provider retry after a scripted HTTP 500), a dry run that proves
no binary is even looked for, the verifier-isolation case (a scripted agent
rewrites `test.sh` to trivially pass, and the task fails on the tamper with the
protected file named in the record), and the budget case (a cap that fits one
reserved invocation refuses to schedule the second). They run only when a
rally binary is present (`RALLY_BIN` or `target/debug/rally`) and skip instead
of failing otherwise; the exact token assertions are 2 requests, 220 input,
20 output, prefix 100, accumulated 20.

Result JSON example: `target/rally-eval/latest.json` has the full shape
(model `eval-mock/mock-1`, adapter `stub`, checkout commit `cd02d1e…` with
`dirty: true`, dataset `rally-tiny 0.1.0`). `tests/golden/result.json` is the
same shape with volatile values normalised, kept as the schema golden.

**No live-model run was performed.** It requires the owner's approval,
`--mode live --live` and `--budget`.

## Limitations

- Mocked runs prove the harness plumbing, accounting and lifecycle, **not**
  model quality: the replies are scripted.
- Prefix/accumulated token split is *derived* from step prompts
  (prefix = first prompt; accumulated = Σ max(0, prompt_i − prefix)), not a
  provider-reported field.
- Auxiliary spend recorded only as `UsageRecorded` (titles, compaction,
  warming) is absent from both the step JSONL and the per-provider usage
  report; the reconciliation records the delta rather than guessing.
- `requests` is completed steps plus retry events: a failed attempt that never
  produced an assistant message has no token record of its own, so its spend
  is only visible through the provider report (which also omits it today).
- The live path is implemented but unproven in this phase (not run).
- Multi-agent collaboration is live-only: the mocked provider scripts one
  session at a time.
- Concurrent task execution is implemented but exercised only at concurrency 1
  in this phase (a budget file is needed to ask for more).
- Fixtures are small by design; they are harness tests, not capability
  benchmarks.

## What remains

- Running the live fixtures with owner approval and a budget, then recording
  the baseline (see `benchmark-and-evaluation.md`).
- HO-40: the paired A/B protocol over these results.
- More mocked lifecycle tasks (interrupt/resume, compaction) once the rally
  runtime exposes the needed scripted seams.

## Pricing provenance addendum (2026-12-12)

This addendum supersedes the pricing parts of the schema sections above; the
rest of the record is unchanged.

**The problem.** `openai/gpt-6.2-sol` as resolved in this environment is not
the direct API: its settings point at the ChatGPT/Codex subscription backend
(`baseURL: https://chatgpt.com/backend-api/codex`, package
`@opencode/ai/providers/openai/responses`, a `chatgpt-account-id` header), and
the catalog reports no cost for it. Published API prices therefore describe a
route the run is not on, and must never be presented as the charge.

**Manifest fields added** (`model.pricing`):

- `provenance` (required): `source_url`, `route` (what the prices describe),
  `date`, and `basis` (`api_equivalent` or `provider_charged`).
- `tiers[]` (optional): `above_prompt_tokens`, all four explicit multipliers
  (`input_multiplier`, `output_multiplier`, `cache_read_multiplier`,
  `cache_write_multiplier`) and its own `provenance`. No tier exists unless a
  manifest declares it; the >272K threshold and Fast/Batch multipliers are
  never hardcoded.
- `allow_api_equivalent_estimate` (default `false`): keep the estimate on a
  subscription route, with the actual charge recorded as not known.
- `cache_read` / `cache_write` are `Option<f64>`: absent means "no declared
  price", not "free".

**Arithmetic rule.** Per request, with the tier selected by that request's
prompt (`input + cache_read + cache_write`, strictly above the threshold):

```
cost = input·P_in·m_in + cache_read·P_read·m_read + cache_write·P_write·m_write
     + (output + reasoning)·P_out·m_out        (all per million tokens)
```

`input` is non-cached input, so cache-write tokens are charged once at the
write price and never at the input price. A used token class with no declared
price makes the estimate unknown; one unknown request makes the whole run's
estimate unknown rather than a partial sum.

**Refusal rule.** A live run is refused when the price basis is
`api_equivalent`, the route detected from the isolated rally config is a
subscription route (`chatgpt.com` host or a `chatgpt-account-id` header), and
`allow_api_equivalent_estimate` is not set. A live run with no price list is
refused too (its reservation cost would be unknown, and unknown is not zero).
Detection reads `rally.json`/`rally.jsonc`/`opencode.json[c]` locally before
launch; it makes no request, and it cannot see a route that the config does not
name (that stays `unknown`).

**Result fields.** `CostRecord` now carries `rally_recorded_usd`,
`estimated_api_equivalent_usd`, `pricing_provenance`, `pricing_basis`,
`resolved_route`, `cost_kind` (`actual_charge` | `api_equivalent_estimate` |
`unknown`) and `estimate_unknown_reason`. The two amounts are never merged.

**Provenance strings embedded in the shipped mock dataset**
(`datasets/tiny/manifest.json`): `source_url`
`https://example.invalid/rally-eval-synthetic-tariff`, route `scripted local
OpenAI-compatible mock provider (no real model, no bill)`, date `2026-12-10`,
basis `api_equivalent`, `allow_api_equivalent_estimate: true`.

**Verification (2026-12-12).** `TMPDIR=/var/tmp/rally-tmp cargo test -p
rally-eval`: 53 unit tests (14 new: 13 pricing tests plus the cost-kind test; the old accounting estimate test moved into pricing), 4 adapter, 4 mocked-run and
2 report-schema tests passed, 0 failed. No live request was made. The new tests
are `cache_write_tokens_are_charged_once_at_the_write_price`,
`cache_read_tokens_use_the_read_price`,
`a_missing_cache_price_is_unknown_only_when_that_cache_was_used`,
`a_declared_tier_applies_above_its_threshold`,
`no_tier_is_applied_unless_the_manifest_declares_it`,
`a_tier_without_provenance_is_refused`, `pricing_validation_names_the_bad_field`,
`a_request_with_an_unknown_price_makes_the_run_unknown`,
`a_subscription_route_is_detected_from_the_config_markers`,
`the_route_is_read_from_rally_json`, `jsonc_comments_are_ignored_but_strings_are_not`,
`api_equivalent_pricing_on_a_subscription_route_needs_an_explicit_opt_in`,
`a_live_run_without_a_price_list_is_refused` and (in `result.rs`)
`a_subscription_route_never_labels_a_recorded_number_as_a_charge`.
