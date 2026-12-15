# Rally Desktop

A native desktop GUI for [rally](../../README.md), built with **Tauri 2** and
vanilla TypeScript + Vite. It is a second frontend alongside the TUI — both
talk to the same rally server, so sessions and chats are shared.

## Run it

```sh
# 1. start the backend (from the workspace root)
rally serve

# 2. in another terminal, start the GUI
cd crates/rally-desktop
npm install
npm run tauri dev
```

To attach to a different backend (including a remote one), set
`RALLY_SERVER_URL=http://user:password@host:port` before launching (the
`opencode` username and generated password are printed by `rally serve`).
Without it the app probes ports 4096 and 3000.

### dwm window rules

The window reports `WM_CLASS = "rally", "Rally"`. To make it open the way you
want (e.g. floating and centered on tag 4), add this line to `rules[]` in
`~/.config/dwm/config.h`:

```c
{ "Rally", NULL, NULL, 1 << 3, 1, 1, 0, 1, -1, 1160, 760 },
```

Panels are responsive: the left sidebar collapses below ~900px and the right
inspector closes below ~1100px. Both can still be toggled manually from the
titlebar or with the keyboard shortcuts.

The UI also runs in a plain browser for quick iteration:

```sh
cd crates/rally-desktop
npm install
npm run dev        # http://127.0.0.1:1420, expects rally serve on :4096
```

## What it does

- lists sessions (create/select/refresh)
- shows the chat transcript (user text, assistant text/reasoning/tool parts)
- sends prompts (Enter to send, Shift+Enter for newline), with abort
- picks agent and model
- refreshes live from the `GET /api/event` SSE stream
- shows connection status

The terminal/PTY pane is deliberately not in this first version.

## Build

`npm run desktop:build` produces a `fast-release` binary; the CI workflow
`.github/workflows/desktop.yml` builds a Linux AppImage with the required
WebKit/GTK dev packages installed.

This crate is standalone (its own `Cargo.lock`/`target`), so the core workspace
build never needs Tauri's system libraries.

### Local binary on this machine

The locally built `src-tauri/target/fast-release/rally-desktop` was linked with
an `RPATH` pointing at `/tmp/opencode/osroot`, where this machine's missing
`webkit2gtk4.1-devel` / `gtk3-devel` libraries were extracted (same workaround
used for OpenSSL). Its WebKit helper processes were also repointed to writable
dirs under `/tmp/opencode`. **If `/tmp` is cleared, relaunching requires
re-extracting those deps or rebuilding the binary.** CI builds need none of
this — the AppImage bundles the runtime.

### Terminal drawer

Press ⌘J (or the dock's terminal icon) to open the terminal. The backend must
be started with `rally serve --cors tauri://localhost` so the webview origin is
accepted by the PTY handshake; a ticket from `/api/pty/{id}/connect-token`
authenticates the WebSocket.
