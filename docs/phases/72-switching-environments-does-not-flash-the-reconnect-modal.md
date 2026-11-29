# Phase 72 — Switching environments does not flash the reconnect modal

Switching to another environment (Fleet rail / `ctrl+x e`) changes the SSE endpoint
under an open stream. The reattach went through the same status path as a real
disconnect, so opening a remote chat immediately showed
"Restarting service… / Your session will resume automatically." over it instead of
opening cleanly like a local chat.

## What was done

- `SseMsg::Status` now carries a `switch: bool`. The reconnect loop sets it on the
  status sent after `Outcome::EndpointChanged` (the deliberate reattach), and clears
  it for real failures such as stalls and disconnects.
- `App::on_sse` ignores marked switch statuses, leaving `connection == Connected`,
  the connection clock and the modal state untouched.
- The first version only covered that one status and still failed in the user's
  managed-service mode: instrumenting the live TUI showed the reattach to the remote
  peer over the relay misses the SSE handshake (`Timed out connecting to server`)
  and retries, producing *unmarked* `Reconnecting` statuses. The app now also holds
  `Connected` for a 12 s grace window opened by the switch, until the new
  environment actually answers.
- Live tmux then showed a second cause: even after a successful reattach the
  relay-backed SSE bridge intermittently drops a chunk-request (`STREAM_LINGER`
  900 ms, `STREAM_REQUEST_TIMEOUT` 6 s) and the stream reconnects minutes later.
  The reconnect modal is now suppressed while on a remote environment: the bridge
  resumes from its cursor, and "Restarting service…" would be wrong since the local
  service is not what broke. Real restarts of our own server still draw the modal.
- Regression tests cover the marked switch status, retry timeouts inside the grace
  window, a real local failure after the window, and the absence of any modal on a
  remote environment.

## Files changed

- `crates/rally-tui/src/api/sse.rs`
- `crates/rally-tui/src/app/mod.rs`
- `crates/rally-tui/src/app/tests.rs`
- `crates/rally-tui/src/app/fuzz_tests.rs`
- this record

## Tests run

- `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui --lib api::sse` — 11 passed.
- `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui --lib app::` — 475 passed, 5 ignored.
- `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui --lib` — 760 passed, 5 ignored.
- `TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast` — all green except the two
  known pre-existing failures, `rally-codemode --test stdlib_number` and
  `rally-codemode --test upstream_replay`.
- Live tmux: launched the release binary in managed-service mode, switched to `scraping`, opened
  a remote chat and watched past the 5 s overlay delay and through a relay stream flap — no
  "Restarting service…" / "Connection lost…" modal. A real local-service failure still draws it.
