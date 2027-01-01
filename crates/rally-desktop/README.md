# Rally Desktop

A native desktop GUI for [rally](../../README.md), built with **Tauri 2** and
**React 19 + TypeScript** (Vite, TanStack Router, Tailwind CSS) under
`src-react/`. It is a second frontend alongside the TUI — both talk to the
same rally server, so sessions and chats are shared.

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

The left sidebar collapses to an icon rail below ~900px and can still be
toggled manually from the titlebar or with the keyboard shortcut.

The UI also runs in a plain browser for quick iteration:

```sh
cd crates/rally-desktop
npm install
npm run dev        # http://127.0.0.1:1420, expects rally serve on :4096
```

## What it does

- lists projects and sessions (create/select/refresh), with pin/archive
- shows the chat transcript (user text, assistant text/reasoning/tool parts)
- sends prompts (Enter to send by default, configurable in Settings → Chat),
  with abort and a prompt queue
- picks agent and model per thread
- refreshes live from the `GET /api/event` SSE stream, with in-app/desktop
  notifications for permission requests and finished turns
- command palette (Ctrl+K), settings modal, usage/models/agents catalog pages
- details dock: terminal drawer (PTY, see below), files, changes, browser
  and team panes
- shows connection status

## Scripts

```sh
npm run dev            # Vite dev server (browser iteration, see above)
npm run typecheck      # tsc --noEmit
npm run lint           # oxlint with Rally's own rules (lint/rally-plugin.mjs)
npm run build          # typecheck + production build
npm run tauri dev      # desktop app against a running rally serve
npm run desktop:build  # fast-release desktop binary
```

Unit tests live beside the code as `src-react/**/*.test.ts`; run them with `npm test` (vitest).

Lint is [oxlint](https://oxc.rs) (MIT) with Rally's own JS-plugin rules in
`lint/rally-plugin.mjs`, configured by `.oxlintrc.json`: no native `<select>`
(use the Dropdown component), no raw synthetic `<shell>` XML in rendered
components, and a warning for physical left/right Tailwind classes that break
RTL mirroring (use logical `ms-`/`me-`/`text-start`/`start-` classes; opt out
per line with an `oxlint-disable-next-line` comment naming the reason when a
placement is genuinely physical; only class contexts are checked, and test
files are exempt). Lint runs in CI's frontend job: errors fail, RTL warnings
print. The built-in oxlint rule categories are
deliberately off for now — this config enforces Rally's rules only; enabling
the stock correctness rules is a separate staged change. Measured 2026-12-31
on the agent computer under parallel-lane load (266 files, median of 5):
lint 3.7s vs `tsc --noEmit` 54s, so lint is cheap enough to run on every save.

The Factory page (`/factory`) is a real local board: a core dispatcher
(`src-react/lib/factory.ts` — ticket schema, gates, ledger) persisted in the
browser profile's local storage (`src-react/lib/factoryLocal.ts`), labelled
local in the UI. Tickets are created, dispatched, evidenced, parked and
merged through its gates there; dispatch records the plan locally and does
not spawn agents from the page.

## Build

`npm run desktop:build` produces a `fast-release` binary; the CI workflow
`.github/workflows/desktop.yml` builds a Linux AppImage with the required
WebKit/GTK dev packages installed. The AppImage bundles the GStreamer
media framework (`bundleMediaFramework`) so HTML5/MSE video (YouTube)
plays without system codec packages; CI installs the GStreamer plugin
packages on the build host and verifies the extracted AppImage with
`scripts/verify-appimage-media.sh`. The .deb/.rpm declare the same
plugin packages as dependencies instead.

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
