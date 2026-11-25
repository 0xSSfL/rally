# Phase 47 — failover is on by default, and findable in Settings (feat/router-default)

**Done.** Phase 39 shipped the router but made it strictly opt-in: `Config::default()` had
`enabled: false` and `is_active()` demanded a written `chain`, `rotate_accounts` or `policy`. The
report was "I can't find it in Settings", and the deeper problem was that a working setup needed a
hand-written `cli.json` block that nothing in the UI mentioned. Both are fixed.

- **On by default.** `Config::default()` is now `enabled: true` with `DEFAULT_ON` (all five
  availability reasons), and `is_active()` is just `enabled && !on.is_empty()` — the "has
  candidates" clause is gone, because the policy tier ranks the catalog and therefore always has
  somewhere to go. `enabled: false` and `on: []` remain the explicit opt-outs; an absent `router`
  block, an empty `router` object and a malformed one all decode to the active default.
- **The guard that makes this safe.** With the router always on, a session whose catalog offers one
  model would have reached `on_failure_with` with nothing untried and returned `Switch::Exhausted`,
  rewriting every ordinary error as `"… (provider router tried all 0 fallback entries for
  rate_limit)"`. `on_failure_with` now returns `Switch::No` unless `tried.len() > 1` — that length
  is exactly "at least one candidate was walked", since `set_model` seeds `tried` with the user's
  own model. This mirrors the `walked` flag `Router::on_failure` already used for the no-catalog
  path. An always-on default would otherwise have made errors strictly worse for anyone with
  nothing to fail over to.
- **Settings rows.** `/settings` gained a `Router` group: **Automatic failover**
  (`router.enabled`), **Switch order** (`router.policy`, the three `Policy` values) and **Rotate
  accounts** (`router.rotate_accounts`). All three drive the existing generic `values` stepper, so
  `change_setting` needed no new arm, and `edit_config_text` creates the missing `router` object
  (`insert_nested_path_creation` / `set_nested` already pinned that), so changing a row on a machine
  with no `router` block writes `{"router": {"enabled": false}}` rather than failing. `cooldown_ms`,
  `max_cooldown_ms`, `chain` and `on` were left in `cli.json`: a left/right stepper has no sensible
  semantics for lists, and the two ms rows would have needed their own stepping arms plus footer
  formatting to avoid printing a raw `60000`.
- **Docs.** `docs/USAGE.md` "Provider router" now opens with the on-by-default truth and leads with
  how to turn it *off*. It gains a "Many providers, one key each" subsection for the shape that
  prompted this (several single-key providers serving the same model: `policy` handles it, a chain
  is not required, and `rotate_accounts` does **not** help because it rotates labels within one
  provider). It also documents the new guard, and states honestly that a model with no cost entry
  counts as free in `free_first` and as `0` in `cheapest`, so a chain is the way to pin an order.

- **`runs_do_not_stop_early` needed a router opt-out.** The always-on default broke
  `crates/rally-core/tests/stops.rs`, and the failure was real, not flaky: it runs three cases on one
  `App` sharing one `XDG_STATE_HOME`, case 2 returns a deliberate `429 Retry-After: 60`, and the
  router recorded that cooldown globally (as designed). Case 3 then fails over *before* its first
  request. The policy tier ranks the whole `models.dev` catalog, not only the one `mock/m1` this
  project declares, so it switched to a real `opencode/*` free model — proven by instrumenting
  `preflight` and reading the ranked list, then restoring the file byte-for-byte — and the mock never
  served case 3's first request. That test covers tool panics, interrupts and permission asks, not
  failover, so it now writes `{"router": {"enabled": false}}` with a comment explaining why, and its
  assertions are untouched.

Files: `crates/rally-core/src/router.rs` (`DEFAULT_ENABLED`, `DEFAULT_ON`, `Config::default`,
`from_value`, `is_active`, `on_failure_with`; the now-unused `Config::policy_set` field removed —
`is_active` was its only reader and `Debug`/`Clone` the only user), `crates/rally-core/tests/stops.rs`
(router opt-out only), `crates/rally-tui/src/app/commands.rs` (`settings`), `docs/USAGE.md`, `PHASES.md`.

Tests run (`TMPDIR=/var/tmp/rally-tmp CARGO_TARGET_DIR=$HOME/.cache/rally-target-ws`):
- `cargo test -p rally-core --lib router::` — **26 passed**, 0 failed. `config_is_opt_in` became
  `config_is_on_by_default_but_can_be_disabled` (asserts the active default, both opt-outs, and that
  an empty `router` object is not an opt-out); new
  `an_active_router_with_nothing_to_try_keeps_the_original_error` pins the guard — one-model
  catalog → `Switch::No`, and a second failure after a real switch → `Switch::Exhausted`, with the
  same failure twice still reporting once.
- `cargo test -p rally-core --test stops` — **1 passed**. `cargo test -p rally-core --test failover`
  — **1 passed** (real failover still switches).
- `cargo test -p rally-tui` — **642 passed**, 0 failed, 5 ignored.
- `cargo test --workspace --no-fail-fast` (final source, after the `policy_set` removal) — 213 suites,
  **3347 passed, 11 failed, 14 ignored**. Every failure was checked, and none is from this change:
  - **5 known pre-existing** `rally-codemode`: `--test stdlib_number` (`Math.acosh`/`Math.atanh` last
    digit — platform libm rounding) and `--test upstream_replay` (Date parity in the recorded TC39
    executions).
  - **`rally-core --test permission_always`** — `always_reply_saves_rule_for_session_project` fails in
    isolation on this branch *and* on clean `main` (`b75de7e`), 3/3 runs, same `Err(per_request_id)`
    from `Permissions::reply`'s `pending.shift_remove`. Pre-existing, unrelated to the router.
  - **`rally-core --test local_providers`** — 4 `lmstudio_*` "condition not reached in time" under
    parallel load; **20 passed** when rerun alone. Timing.
  - **`rally-tui --lib perf_frame_cost_independent_of_transcript_length`** — 83.09 ms against a 40 ms
    budget under load; **passes alone** with `perf_flood_keys_responsive`.
  - **`rally --test e2e run_stopped_by_a_signal_cancels_and_exits_at_once`** — a 1.9 s shutdown budget;
    **passes alone**.
- NOT committed/pushed — pending human validation.
