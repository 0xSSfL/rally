# Phase 39 — automatic provider failover, remembered across turns (feat/auto-failover)

**Done.** The request: when a model or account hits its token/rate/quota limit, rally must switch to
the next available one automatically — on **every** provider, not just `100milionseek` — and it must
keep checking provider/model status rather than rediscovering the same dead account on each turn.

Before, the router was reactive and turn-scoped: `Router` was created at the start of a turn
(`runner.rs`) and dropped at the end, so nothing survived. Turn two paid the same 429 as turn one.

- **New persistent registry** — `crates/rally-core/src/health.rs`: `State`, `Key` (provider, account
  label, model), `Record` (state, kind, `last_error`, `retry_at`, `failures`, `last_ok`) and
  `Health::{load, get, records, available, remaining_ms, next_change_ms, record_failure,
  record_success, prune, save, update, path, now_ms}`. Stored at `~/.local/state/rally/health.json`,
  written atomically (0600, temp + rename), merged with what is on disk under an exclusive `flock`
  so several sessions and even several processes can record at once without losing each other's
  knowledge. Entries are pruned once they are long past. Only availability problems are recorded —
  a content filter or a malformed request records nothing, so a bad request cannot poison a healthy
  account.
- **Policy router** — `crates/rally-core/src/router.rs`: `Policy` (`same_model_first` default,
  `free_first`, `cheapest`), wildcard `ChainEntry` (`provider/*`, `provider/*/*`), `Arena` (catalog +
  credentials + registry + clock) with `rank()` producing deduplicated candidates in tier order
  (chain → account rotation → policy), `preflight()` for "switch before spending a request",
  `on_failure_with()` for the reactive path, and `cooldown_for()` (base doubling per consecutive
  failure, capped; a provider's own `Retry-After` wins when sane, and is clamped so a hostile or
  bogus header cannot park an account for years or poison comparisons with NaN).
- **Runner wiring** — `crates/rally-core/src/runner.rs`: `preflight` runs before each step's request
  and reloads the context when it switches; both failure paths (`Outcome::Retry` and
  `StepError::Failed`) record into the registry *before* choosing the next candidate, so the switch
  sees the failure it is reacting to; the arena is fed from the location's cached catalog
  (`plugins.catalog`) rather than rebuilt per failure, with a fallback to the chain-only path when no
  catalog exists yet. `Router::current_account`/`set_account` keep the registry key consistent
  between the failure and the preflight check — a mismatch would make a cooldown invisible.
- **Config** — `crates/rally-config/src/cli/schema.rs`: `policy`, `rotate_accounts`, `cooldown_ms`,
  `max_cooldown_ms` added to the `router` block. Two hazards in that decoder shaped the design:
  it is whole-file all-or-nothing, so a key **missing** from the spec list is silently stripped,
  and a key **rejected** by a `Spec::Lit` drops the entire `cli.json` — keybinds, animations and
  all. `policy` is therefore a plain string that `router::Config::from_value` validates, and a typo
  is reported once as a transcript warning ("Provider router configuration problem: unknown router
  policy `cheapestt`…") while everything else in the file keeps working. A `Retry-After` from a
  provider is clamped to `max_cooldown_ms`, so a hostile or bogus header cannot park an account.
- **TUI** — `crates/rally-tui/src/app/health.rs`: `/health` panel listing every recorded model with a
  text state label plus colour, the remaining cooldown, a `N available · M cooling down` header, an
  empty state, and "unknown" for a remote location (never this machine's state by proxy).
- Docs: `docs/USAGE.md` "Provider router" rewritten (wildcards, policy, account rotation, cooldowns,
  the health registry, `/health`).

Files: `crates/rally-core/src/health.rs` (new), `crates/rally-core/src/router.rs`,
`crates/rally-core/src/runner.rs`, `crates/rally-core/src/lib.rs`,
`crates/rally-core/tests/failover.rs` (new), `crates/rally-config/src/cli/schema.rs`,
`crates/rally-config/tests/cli.rs`, `crates/rally-tui/src/app/health.rs` (new),
`crates/rally-tui/src/app/health_tests.rs` (new), `crates/rally-tui/src/app/{commands,input,mod}.rs`,
`crates/rally/tests/golden/wizard.json`, `docs/USAGE.md`, `AGENTS.md`, `PHASES.md`.

Tests run:
- `cargo test -p rally-config` — **210 passed**, 0 failed (156 unit + 19 CLI + 34 config + 1
  instruction fallback). `router_keeps_the_file_when_the_policy_is_unknown` replaces the old test that
  asserted the *whole* file was dropped on a typo'd policy — the behaviour that made a mistyped
  `policy` look like "all my settings stopped working".
- `cargo test -p rally-core --lib router::` — **24 passed**, 0 failed (adds
  `a_hostile_retry_after_cannot_park_an_account_forever` and
  `preflight_keeps_the_account_in_step_with_the_model_it_switched_to`).
- `cargo test -p rally-core --test failover` — **1 passed**, 0 failed. End to end against a mock
  OpenAI-compatible server: turn one 429s on the session's model, switches to the chain's fallback
  and finishes; the failure is in the registry with a live cooldown; a **new session's** turn then
  skips the cooling-down model entirely (it is never called) and runs on the fallback, and the
  fallback's own health stays clean while the original failure count is not reset by the switch.
- `cargo test --workspace --no-fail-fast` — **3287 passed, 5 failed, 213 suites**, and the 5 are
  entirely in the two pre-existing `rally-codemode` suites, each verified to fail identically on
  `main` at `43e2d86`:
  - `--test stdlib_number` — 2 failed. Last-digit differences in `Math.acosh`/`Math.atanh`
    (`1.3169578969248166` vs `…8`), i.e. the platform libm's rounding, not a rally change.
  - `--test upstream_replay` — 3 failed. Upstream Date-parity mismatches in the recorded TC39
    executions (`setters on an invalid Date answer NaN without overwriting a time set during
    coercion`).
  Everything the phase touches is green: `rally-core` 243 unit (+1 from the new router test) plus
  1 failover, `rally-config` 210, `rally-tui` 605, `rally` 113.
- One flake worth naming: `rally-codemode --test upstream_2_2 long_built_in_work_still_times_out`
  failed once under full parallel load and passed twice in isolation on both branches — a timing
  test, not a regression. It passed in the final run.
