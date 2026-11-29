# Phase 79 — `ctrl+tab` reads a remote chat in place

## What was done

`ctrl+tab` / `ctrl+shift+tab` (`fleet.next` / `fleet.previous`) walk the fleet rail's chats. When
the chat lives on another machine, the key used to move the whole TUI to that environment (the
same `apply_switch` path `enter` takes). Switching environments is a heavier action than reading
one chat: it tears down the local tabs, the SSE stream and the drafts, and it is not what someone
pressing a cycle key asked for.

Now a remote chat reached by `ctrl+tab` opens a **read-only preview dialog** instead:

- the dialog shows the chat's real **whole** transcript (the same renderer as a routed session),
  above a `Read-only: <machine> · <cost>` banner. The fetch follows the message cursor to the
  oldest page, so a long chat is not cut off at the newest page the way a single request would;
- **nothing on this machine moves** — the route, `opts.url` / `opts.directory`, the live `Client`
  and its SSE stream, the session store and the prompt are untouched;
- the preview keeps its **own scoped state**: a `Client` pointed at the machine's endpoint, a
  `Store`, and a shell-output map. The scoped client is created once when the preview opens; it is
  not a clone of the app's client, so a switch elsewhere can never carry it to another server;
- selecting another remote chat replaces the dialog rather than stacking it;
- `esc` closes it and drops the scoped state;
- an in-flight fetch is dropped if the dialog was closed or another chat opened meanwhile (the
  callback checks the dialog purpose and the preview's machine + session before writing).

`enter` on a remote rail chat still switches the environment, as before. A machine that cannot be
resolved (no switch hook, or `Ok(None)`) is a warning toast, never an empty preview.

## Files changed

- `crates/rally-tui/src/app/remote_preview.rs` (new) — `RemotePreview`, `open_remote_preview`,
  the fetch, the width refresh and the dialog body.
- `crates/rally-tui/src/app/remote_preview_tests.rs` (new) — separation, framing, close/replace,
  unreachable machine, scoped-store rendering.
- `crates/rally-tui/src/app/fleet.rs` — `open_rail_chat_mode(.., preview)`: `fleet_cycle` previews,
  `fleet_jump` and `enter` still switch.
- `crates/rally-tui/src/app/tcache.rs` — `transcript_env_store` / `transcript_ctx_store`, so the
  renderer can read a store other than the routed one (and that store's shell output).
- `crates/rally-tui/src/app/view.rs` — `render_store_transcript_lines`, the whole-transcript
  reference renderer applied to a scoped store; the draw pass rebuilds preview lines on a resize.
- `crates/rally-tui/src/app/mod.rs` — the `remote_preview` field and module registration.
- `crates/rally-tui/src/app/input.rs` — closing the preview dialog clears the scoped state.

## Tests run

- `cargo test -p rally-tui --lib` — **795 passed, 0 failed, 5 ignored** (includes the 7 new
  `remote_preview_tests` and the two updated `fleet_tests` that used to assert the old
  switch-on-`ctrl+tab` behaviour).

## Behaviour change worth noting

`ctrl_tab_reaches_a_remote_chat_and_switches_to_its_machine` became
`ctrl_tab_reaches_a_remote_chat_and_previews_it_in_place`: the old test pinned exactly the
behaviour the user asked to remove. `enter` on a remote rail chat still switches, and its test
(`enter_on_a_remote_rail_chat_switches_through_fleet_switch`) is unchanged and still green.
