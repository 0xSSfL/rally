# Phase 84 — `ctrl+tab` switches again; the read-only preview is removed

Reverses phase 79 (`79-ctrl-tab-reads-a-remote-chat-in-place.md`) and phase 83
(`83-remote-preview-reads-one-page.md`). Both are kept as history; this entry says why they were
undone.

## Why

Phase 79 made `ctrl+tab` on a remote rail chat open a read-only preview dialog instead of switching
environments. That was the wrong call. `ctrl+tab` is how you move between chats; a chat reached that
way should open exactly like a local one — writable, no dialog, no banner. Switching to a chat in
another environment and landing in a read-only view is a worse outcome than the environment switch
it replaced.

The preview also read through the relay's loopback proxy, where each request is a full round-trip
under a 25 s ceiling, so a remote chat sat on `Loading chat…` for tens of seconds and looked broken.

## What was done

The preview is gone in full:

- `crates/rally-tui/src/app/remote_preview.rs` and its tests — deleted.
- `fleet.rs` — `open_rail_chat_mode(.., preview)` removed; `fleet_cycle` calls `open_rail_chat`
  again, so `ctrl+tab` / `ctrl+shift+tab` take the same switch path as `enter` and `fleet_jump`.
- `mod.rs` — the `remote_preview` field and module registration removed.
- `input.rs` — the `esc` cleanup for the preview dialog removed.
- `tcache.rs` — `transcript_env_store` / `transcript_ctx_store` removed; the renderer reads the
  routed store again.
- `view.rs` — `render_store_transcript_lines` and the resize rebuild removed.
- `fleet_tests.rs` — `ctrl_tab_reaches_a_remote_chat_and_switches_to_its_machine` restored.

The eight files are byte-identical to their state before phase 79.

## Files changed

- `crates/rally-tui/src/app/{fleet,fleet_tests,input,mod,tcache,view}.rs` — reverted.
- `crates/rally-tui/src/app/remote_preview.rs`, `remote_preview_tests.rs` — deleted.

## Tests run

- `cargo test -p rally-tui app::fleet_tests` — the restored
  `ctrl_tab_reaches_a_remote_chat_and_switches_to_its_machine` passes alongside the rest.
