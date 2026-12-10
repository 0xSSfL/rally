# Phase 103 — free models work without an environment variable

Phase 102 added the Bun transport behind `RALLY_ZEN_BUN_TRANSPORT=1`. It worked, but only for a
process that had the variable. The normal path — the TUI talking to the background service — loads a
*saved* env map from `~/.local/state/rally/service.json`, which is empty, so the flag silently did
nothing and free models stayed refused. A user was expected to know an env var that, on the path they
actually use, had no effect.

## What was done

The gate now decides from the request itself instead of a variable:

- **Anonymous requests to the Zen gateways go over Bun with no configuration.** The official gateways
  refuse an anonymous client on rally's Rust transport, and an anonymous request is exactly the one
  that needs the other transport. "Anonymous" means no `authorization` header, or the free tier's
  `Bearer public` placeholder (case-insensitive, trimmed).
- **A request carrying a real credential stays on Rust**, exactly as before. Bun was never needed
  there, and its cost — a separate runtime per request — buys nothing for a signed-in or paid call.
- **The flag is now only an override, in both directions.** `RALLY_ZEN_BUN_TRANSPORT=1`/`true` forces
  Bun for every eligible host, authenticated or not (unchanged from phase 102); `0`/`false` forces
  Rust everywhere, which is the opt-out.
- The provider, scheme, userinfo and host boundaries are unchanged: `opencode` / `opencode-go`,
  `https`, no URL credentials, host exactly `opencode.ai` or ending `.opencode.ai`.

`selected` gained the headers it judges. `execute_for_provider` passes the **post-hook** headers —
`normalize_headers` over the hooked request when a hook rewrote it — because a `http.request` hook can
add or strip the credential, and the credential actually sent is what decides.

## Files changed

- `crates/rally-ai/src/route/transport/zen_bun.rs` — `selected` takes `&Headers` and adds the
  `anonymous` predicate; module doc rewritten.
- `crates/rally-ai/src/route/transport.rs` — one call site builds the effective headers and passes them.
- `crates/rally-ai/src/route/transport/zen_bun/tests.rs` — the selection test rewritten: anonymous
  with no flag selects, a real key does not, `0` opts out, `1` forces, and the host/provider
  boundaries hold for both anonymous and forced.
- `README.md`, `context.md`, `crates/rally-ai/README.md` — describe the default instead of the flag.

## Tests run

`cargo test -p rally-ai zen_bun -- --test-threads=1` — **17 passed, 0 failed**.

A first run showed 12 failures; they were the harness, not the code. `RALLY_TEST_BUN_PATH` pointed at
an upstream binary without `BUN_BE_BUN=1`, so the helper ran as that CLI (reporting Node's
`v26.3.0`) and emitted nothing the frame reader understood. With `BUN_BE_BUN=1` set alongside it,
every transport test passes. The tests' own error message named the cause correctly
("check RALLY_BUN_PATH points to Bun 1.4.4").

Verified against the live gateway after the change: `opencode/subq-savant-1.4-free` and the other
free models answer with **no** environment variable set.

## Not this phase

The bundled catalog snapshot is behind the live feed (132 vs 161 `opencode` models). Separate.
