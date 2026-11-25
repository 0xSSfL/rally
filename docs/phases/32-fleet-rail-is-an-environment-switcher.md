# Phase 32 — Fleet rail is an environment switcher (feat/ocd-replace)

**Done.** `enter` in the fleet rail (`ctrl+x e`) switches the TUI to the
selected machine's environment instead of opening the read-only summary:

- `crates/rally-tui/src/app/fleet.rs`: new `App::fleet_switch()` — the rail's
  `enter` handler: remote chat → `App::apply_switch()`; local chat →
  `fleet_open()` (unchanged session route); machine header → switch too
  (works with zero chats beneath it). `App::apply_switch()` moves the client
  and the stored options (`opts.url`/`opts.password`) to the endpoint via
  `Client::set_endpoint` — the swappable `Conn`, so the SSE stream follows;
  it also returns to Home and drops dialogs. When the machine cannot be
  switched to from here (no hook, `Ok(None)`), the chat's summary dialog is
  shown as before; a hook error toasts.
- `crates/rally-tui/src/app/fleet.rs`: new `SwitchHook` type — same
  injection pattern as `FleetSource`: the TUI cannot link `rally-connect`
  (relay transport), so the endpoint is resolved by the binary that can.
- `crates/rally-tui/src/app/mod.rs`, `crates/rally-tui/src/lib.rs`:
  `TuiOptions::switch_env` field + `SwitchHook` re-export.
- `crates/rally/src/commands/mod.rs`: `switch_env_hook()` — reads the
  `Machines` table: `Target::Url` → `Endpoint{url, password}`; `Target::Ssh`
  → `Ok(None)` (no SSH-tunnel helper is wired into the TUI yet). Wired into
  `tui_options()`.
- `crates/rally-tui/src/app/fleet_tests.rs`:
  `enter_on_a_remote_chat_switches_the_environment` and
  `enter_on_a_machine_header_switches_without_a_chat` — enter on a remote
  chat targets the machine (`a.client.base()`), enter on a machine header
  with zero chats switches too, both idempotent on a second call.
- `docs/FLEET.md`: key-table rows updated for the new `enter` behavior.
- Tests: `cargo test -p rally-tui --lib fleet` — 16 passed, 0 failed
  (includes the two new tests; the old read-only-summary and
  local-chat-open tests are unchanged and still pass).
- `cargo check -p rally-tui -p rally` — clean (one pre-existing warning in
  `rally-backend`).
- NOT committed/pushed — pending human validation.
