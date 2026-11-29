# Phase 81 — Claim settings through config normalization

Phase D declared `experimental.subagent_claim_enforce` and
`experimental.subagent_claim_ttl_ms` in the config schema but dropped them during normalization,
so `CoreHost::claim_check` read the flag directly from the location's config files. This change
wires both keys through v1→v2 normalization and the per-field fold, and makes the host read the
folded config instead.

## What was done

- `normalize_experimental` now decodes `subagent_claim_enforce` as a bool and
  `subagent_claim_ttl_ms` as a non-negative integer, the same way as `subagent_depth` and
  `subagent_max_active`. Malformed values are skipped individually with an `invalid` diagnostic at
  the key's own path; no value is logged.
- `fold.rs` gained `subagent_claim_enforce` and `subagent_claim_ttl_ms` accessors that read the
  highest-priority document setting each field independently, so a later document that only sets
  another experimental key no longer hides an earlier value. Defaults stay `false` and `None`.
- `CoreHost::claim_check` now reads the enforcement flag through the location's folded config via
  `self.app.plugins.entries(key)`. When no location or config is available it falls back to `false`
  rather than failing. The `FILE_CLAIMED_BY` behaviour is unchanged.
- `normalize_tests.rs` gained three tests: round-trip of both keys (`true`/`false`, TTL `0` and a
  large value), malformed-value diagnostics at the right paths, and fold precedence across two plus
  three documents.
- No `crates/rally-core/tests/claim_config.rs` was added; the enforcement path is already covered
  by the Phase D tool test suite and the new fold tests cover the config precedence that replaced
  the direct file read.

## TTL follow-up seam (not in this change's owned files)

The 10-minute expiry still lives in `crates/rally-tools/src/tools/subagent_control.rs`:
`ClaimTool::execute` uses `input.ttl_ms.unwrap_or(600_000)` at line 434. The normalized value is
available to tools through `rally_config::fold::subagent_claim_ttl_ms(&location.entries)`, but the
tool does not own config entries. To thread it, add a TTL field to
`rally_tools::host::ToolConfig` (the same place `subagent_depth` / `subagent_max_active` live),
set it in `rally_core::runner::tool_runner` from
`rally_config::fold::subagent_claim_ttl_ms(entries)`, and change `ClaimTool::execute` to
`input.ttl_ms.or(ctx.config.subagent_claim_ttl_ms).unwrap_or(600_000)`. Those files were not owned
by this task and were left untouched.

## Files changed

- `crates/rally-config/src/normalize.rs`
- `crates/rally-config/src/fold.rs`
- `crates/rally-config/src/normalize_tests.rs`
- `crates/rally-core/src/host.rs`
- `docs/phases/81-claim-config-normalization.md` (new)

## Tests (verbatim results)

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-config -p rally-core --no-fail-fast` — exit 0,
67 test-result lines, all `ok`:

```
targets=67 passed=887 failed=0 ignored=0
```

The first eight lines, verbatim:

```
test result: ok. 162 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.07s
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 19 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s
test result: ok. 44 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.29s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 319 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.81s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.53s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 21.89s
```

`TMPDIR=/var/tmp/rally-tmp cargo check -p rally --tests` — `EXIT=0`.

One earlier run of the same two crates reported
`automation_event::opens_a_watch_that_a_2_3_1_process_created_in_the_same_database` as
`Elapsed(())` after 57 s, while other worktrees ran concurrent suites. Rerun alone:
`test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 13 filtered out; finished in 3.44s`.
It is a load-sensitive MCP-stream timeout, not this change.

No core integration test file was added: a deterministic `claim_check` test needs a loaded plugin
location, and the config behaviour it would exercise is covered by the fold tests plus the existing
Phase D tool tests. `crates/rally-core/tests/claim_config.rs` was therefore not created.
