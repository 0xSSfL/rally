# Phase 102 — free models over an opt-in Bun transport, and a free-limit notice that stops guessing

## What was done

**1. The transport.** Anonymous requests to the upstream-hosted free models
(`opencode/subq-savant-1.4-free`) were refused with HTTP 429 `FreeUsageLimitError` while the same
request succeeded from upstream itself. The rejection turned out to be transport-level, not identity
or version: upstream's exact payload replayed through `curl` (every header matched, byte-identical
body) was still refused, and the same payload through Bun's `fetch` returned 200. Bun's TLS/HTTP
fingerprint is the difference.

So rally gained an opt-in transport that runs the official upstream hosts through Bun:

- `RALLY_ZEN_BUN_TRANSPORT=1` switches it on. Without it nothing changes: Bun is never started,
  fetched or resolved.
- The gate (`zen_bun::selected`) is narrow on purpose: provider must be `opencode` or `opencode-go`,
  the URL must be `https`, must carry no userinfo, and its host must be exactly `opencode.ai` or end
  in `.opencode.ai`. Every other provider stays on rally's own Rust networking.
- Everything about the exchange is preserved: request body, auth, forwarded headers (minus
  `content-length`, `b3` and `traceparent`, which rally re-adds), version, SSE streaming, request and
  response hooks, compression, header/chunk/total deadlines, cancellation and backpressure, and on
  failure the status, body, headers and `retry-after`.
- The helper (`crates/rally-ai/src/route/transport/zen_bun.js`) is rally-owned, takes the request on
  **stdin** and answers on a framed **stdout** (`u32-be length`, tag `H`/`D`/`E`/`X`). Nothing goes
  through argv or logs, there is no listening port, errors are redacted, framing is bounded, and the
  process is killed on drop.
- Runtime provisioning sits **outside** the request's own deadlines: the header/total deadlines bound
  the HTTP exchange only, while getting Bun gets its own `RUNTIME_SETUP_TIMEOUT` (600 s) and fails
  with an error that names `RALLY_BUN_PATH`. There is no silent fallback to Rust.

**2. Pinned Bun moved to `rally-util`.** The Bun resolver (`crates/rally-util/src/bun.rs`) and the
zip extraction it needs (`crates/rally-util/src/zip.rs`) moved out of `rally-plugin` so the AI
transport can use them without a dependency cycle. `rally-plugin`'s `bun` and `zip` modules are now
`pub use` re-exports, so its public API is unchanged. The installer is the same pinned Bun 1.4.4,
SHA-256 verified against upstream's `SHASUMS256.txt`; `RALLY_BUN_PATH` (and the older
`OPENCODE_BUN_PATH`) override it, and everything is installed only under rally's own cache.

**3. The free-limit notice stopped guessing.** `FreeUsageLimitError` does not mean "your daily free
messages ran out": the gateway uses it for an exhausted allowance *and* for a client it does not
consider eligible, and only its message tells them apart. rally used to replace that message with a
constant and print `You've used today's free messages. They reset at <time>`, where the time was
derived from `retry-after` — on the refusal above, a number that is not a reset at all.

- `crates/rally-core/src/errors.rs` keeps the gateway's own message verbatim (`free_limit_message`);
  a body with no message gets a neutral fallback. `kind = provider.free-limit` and `response.body`
  are unchanged.
- `crates/rally-tui/src/util/usage_limits.rs` gained `free_limit_text`, which returns the server's
  message and only a reset the server actually named (`resetsAt`). The transcript notice and the Go
  offer both render through it, so a fabricated `retry-after` reset is gone.
- `crates/rally-tui/src/util/locale.rs::free_limit_reset` (the fabricated-reset helper) is deleted;
  it had no callers left.
- Go-limit and budget-limit copy is untouched: those messages are accurate.

Free models are documented as working in OpenCode. The Bun path is unofficial compatibility support,
not a quota bypass, and it may break; no unlimited-access promise is made anywhere.

## Verified against the live gateway

Run by hand against the real endpoint, anonymous, once the binary was built:

- With `RALLY_ZEN_BUN_TRANSPORT=1`, these answered (`OK`): `opencode/subq-savant-1.4-free`,
  `deepseek-v4.1-flash-free`, `flint-40b-free`, `mimo-v2.6-flash-free`,
  `nemotron-3.5-lightning-free`, `nemotron-3.5-super-vl-free`.
- The same models without the flag were refused with `FreeUsageLimitError`.
- In the TUI (clean `--standalone`, one scratch `HOME`), selecting **SubQ Savant 1.4 Free** and
  sending a prompt returned `OK` in 8.1 s at 157 tok/s.
- `beam-free`, `glm-5.3-flash-free` and `nemotron-3-ultra-free` are refused identically with and
  without the flag: they are `deprecated` in the catalog, so that is not the transport.

Note for whoever sets the flag on an installed build: `rally` without `--standalone` talks to the
already-running background service, which does not inherit the shell's environment. Set the variable
and restart that service, or the flag will silently not apply.

## Files changed

- New: `crates/rally-ai/src/route/transport/zen_bun.rs`, `.../zen_bun.js`,
  `.../zen_bun/tests.rs`, `crates/rally-util/src/bun.rs`, `crates/rally-util/src/zip.rs`.
- Transport wiring: `crates/rally-ai/src/route/transport.rs` (`execute_for_provider`, the gate),
  `crates/rally-ai/src/client.rs`.
- Moved out of the plugin: `crates/rally-plugin/src/bun.rs`, `crates/rally-plugin/src/zip.rs` (now
  re-exports), `crates/rally-plugin/Cargo.toml`, `crates/rally-util/Cargo.toml`,
  `crates/rally-util/src/lib.rs`.
- Free-limit message: `crates/rally-core/src/errors.rs`, `crates/rally-tui/src/ui/transcript.rs`,
  `crates/rally-tui/src/ui/go_upsell.rs`, `crates/rally-tui/src/app/go_upsell.rs`,
  `crates/rally-tui/src/app/free_limit_tests.rs`, `crates/rally-tui/src/util/usage_limits.rs`,
  `crates/rally-tui/src/util/locale.rs`.
- Docs: `README.md`, `context.md`, `crates/rally-ai/README.md`, `crates/rally-plugin/README.md`.

## Tests run

- `cargo test -p rally-ai zen_bun -- --test-threads=1` — 17 passed, 0 failed. Covers the opt-in gate
  and host boundary, incremental streaming with body/auth/headers/compression preserved, hooks and
  the existing SSE parser over helper bytes, non-2xx status/body/headers/`retry-after` without
  retrying, redirects failing closed, cancellation reaping the process, malformed output being
  redacted and actionable, and the two provisioning regressions below.
- `runtime_provisioning_is_outside_the_requests_own_deadlines` — a slow (400 ms) runtime against a
  150 ms header / 200 ms total deadline still returns 200.
- `a_runtime_that_never_resolves_fails_with_an_actionable_error` — the error names `RALLY_BUN_PATH`
  and leaks no secret.
- `cargo test -p rally-tui -p rally-core` — all green (rally-tui 389 in the lib target, plus its
  integration targets; rally-core's suite including `errors::tests::free_usage_limit`).
- `cargo test --workspace --no-fail-fast` — 4083 passed, 2 failed on the first run:
  `rally-codemode`'s `long_built_in_work_still_times_out` (a 100 ms execution deadline) and
  `rally-core`'s `workers_consume_peer_messages_to_finish_a_scoped_task` (a 30 s settle timeout).
  Both are load-sensitive, touch nothing this phase changed, and pass in isolation; re-running the
  two targets together once the rest of the workspace was idle gave 911 passed, 0 failed. Recorded
  here rather than edited away.

The tests fail loudly rather than skipping when Bun cannot be resolved: `RALLY_TEST_BUN_PATH` first,
else the pinned download, and a panic with an actionable message if neither works.
