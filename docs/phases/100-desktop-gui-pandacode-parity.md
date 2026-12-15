# Phase 100 — Desktop GUI: pandacode parity (panel, mentions, terminal, browser agent control)

Continues `79-desktop-gui-tauri-react.md`. Everything below is in
`wt/desktop-gui` on `feat/desktop-gui`, uncommitted, for human validation.

## What was done

### Right panel and dock (reference: pandacode `inset-shell.css`, `inspector-bar.css`, `action-dock.css`)
- The panel is an inset card on the window's right edge (`top-2 right-2 bottom-2`,
  `rounded-2xl`, hairline border, shadow) instead of a full-height slab at
  `right-[60px] top-12`.
- It reserves its column in the content wrapper (`--rally-panel-reserve`,
  consumed by `routes/__root.tsx` with a 150 ms padding transition), so the
  conversation and composer shrink beside it instead of sliding under it.
- The floating dock sits to the panel's **left** and slides with it
  (`right: var(--rally-panel-reserve)`), like the reference.
- Tab strip is the segmented style: icon + label chips, a `+` view menu, and a
  hide button.
- Open: fade + 8 px slide in 150 ms; close: 140 ms out animation before unmount,
  then the reserve and dock offset return. `prefers-reduced-motion` respected.
- Small windows: below 900 px the panel overlays at its own resizable width
  instead of taking the window; below 650 px it becomes a sheet. It no longer
  fills the window just because the window is small.

### `@` mentions (reference: pandacode `file-mentions.ts`)
- `lib/mentions.ts` (new): `mentionToken` (word-boundary `@`, quoted
  `@"path with spaces"`, JSON unescape, 256-char cap), `insertMention`
  (quotes when the path is not `[\p{L}\p{N}_./-]`), `replaceToken`, recents in
  `localStorage` (`rally.mention.recent`, max 8), and `searchProjectFiles`
  (30 s cache, 32 entries, in-flight dedupe).
- The composer resolves the search directory once per project
  (`directory` prop, else `activeProjectDirectory()`), debounces 120 ms, and
  never searches without a directory. Previously an empty location made the
  server search `/home/<user>` and return unrelated files.
- Sections: project files (or recents for an empty query) first, then agents,
  skills and projects. Enter/Tab accept, Escape dismisses, outside click and
  window blur close it.
- `Suggestions.tsx` supports sections, a trigger character, a status line and
  a footer hint.

### Terminal
- Tabs are views on server-owned **persistent** PTYs
  (`/api/experimental/session/{session}/terminal`, `.../connect-token`,
  WebSocket `.../connect` with replay). Closing the drawer or reloading the app
  reattaches the same shell and screen; `exit` still removes the tab.
- Streaming UTF-8 decoder for split multibyte output; resize is forwarded to the
  PTY (150 ms debounce); unexpected closes retry the same PTY 3 times.
- Root cause of the stuck "Connecting…": every attach used `takeover=true`, and
  a second attachment (another window, or a retry) kills the first, so each side
  reconnected and killed the other. Plain attaches now do not take over; an
  explicit Reconnect does. A refused attach (4404 before any `attached` frame)
  reports "This terminal is attached in another window." and never deletes the
  remote PTY. One tab can never adopt the same terminal twice.

### Browser
- Content is the native child webview again (`browser_open` / `browser_bounds`
  / `browser_action` / `browser_close`, the reference's design), not an iframe,
  so sites that refuse framing (YouTube) load. The iframe remains only for a
  plain browser preview outside Tauri. Bounds follow the pane's
  `ResizeObserver` and include the CSS viewport.
- Agent control: `browser_mcp.rs` (new) hosts a loopback MCP server
  (127.0.0.1:47821, std-thread HTTP/1.1, JSON-RPC: initialize, ping, tools/list,
  tools/call) with the finite tools `browser_read`, `browser_click`,
  `browser_type`, `browser_action` (reference: pandacode `browser_agent.js` /
  `browser_inspect`). `browser_agent.js` (new) is the page script: it never
  evaluates agent-supplied code, only an action plus a bounded selector/text.
  The desktop registers `desktop-browser` in rally's own `rally.json` once
  (never overwriting an existing entry).

### Other fixes
- Usage page crash: the server answers `{ data: null }` for usage limits, and
  `Object.keys(null)` took the whole window down. `getUsageLimits` now coerces
  non-objects to `{}`, and `LimitsView` tolerates null.
- Projects in the sidebar showed hashes: the server sends `canonical` and the
  GUI read `name`/`worktree`. `listProjects` now normalizes both and derives
  the folder name.
- Sidebar chats: each project row expands to list its sessions, newest first,
  matched by `projectID` or by directory under the project's worktree, with the
  open thread highlighted.
- Settings stayed reachable when the sidebar is collapsed; Ctrl/Cmd+, opens
  Settings (`lib/keymap.ts`, `routes/__root.tsx`).
- Local servers start page: listeners are project-scoped. Linux discovery reads
  `/proc` (`/proc/net/tcp{,6}` inodes → `/proc/<pid>/fd` → `/proc/<pid>/cwd`),
  names processes from `comm`/cmdline, drops privileged ports, unnamed rows and
  system roots (`/`, `/usr`), and keeps only rows under the open project when
  one is known.
- Chat look: agent replies render Markdown (`components/Markdown.tsx`: headings
  capped at the compact scale, bold/italic/inline code, fenced code, lists,
  quotes, tables, http(s)-only links, React elements instead of `innerHTML`).
  Assistant turns with no text part (only reasoning/tool parts) are skipped
  instead of stacking bare agent labels. The inline parser builds a fresh regex
  per call: a shared global regex had its `lastIndex` reset by recursion, which
  could re-match one token forever and exhaust the webview's memory.
- Copy: every reply has an action row (copy, thumbs feedback saved locally,
  read aloud where supported, a `…` menu with quote-in-reply and plain-text
  copy), fenced blocks have their own copy, and inline code (commands, paths)
  copies on click. `lib/clipboard.ts` tries `navigator.clipboard`, then
  `execCommand("copy")`, then the shell's GTK clipboard (`copy_text`) because
  WebKitGTK does not reliably expose the async clipboard API.
- Notifications (`components/Notifications.tsx`): the server event stream now
  feeds toasts for `permission.asked` ("Permission needed", warning tone) and
  `session.idle` ("Turn finished"), deduped per session, capped at three, and
  mirrored to the desktop notification daemon (`notify-send` /
  `osascript`) only while the window is unfocused.
- Project menu in the sidebar (`…` on each row): pin (pinned projects sort
  first, persisted in `rally.pinned-projects`), archive (hidden from the list,
  revealed by "Show archived (N)", persisted in `rally.archived-projects`),
  project settings and copy path. Each project expands to its chats.
- Ctrl/Cmd + U opens Usage (also listed in Settings › Keybindings).
- Diagnostics (`src-tauri/src/logging.rs`): one timestamped log at
  `$XDG_STATE_HOME/rally/desktop.log` (rotated at 2 MB), covering startup,
  panics with their location, browser/MCP failures and tool timings, and
  frontend errors forwarded from the webview (tagged `terminal`, `browser`,
  `mcp`, `panel`, `api`, `router` or `webview`) via the `log_event` command.
  A watchdog evaluates a trivial script in the main webview every 15 s and
  logs when it stops answering (and when it recovers), so a hang leaves a
  trace even though the page itself cannot report it. The router's error
  component logs route failures and offers "Try again".

## Files changed (this round)

- `crates/rally-desktop/src-react/`: `components/details.tsx`,
  `components/Suggestions.tsx`, `components/Markdown.tsx` (new),
  `components/Notifications.tsx` (new), `components/chat.tsx`,
  `components/BrowserPane.tsx`, `components/shell.tsx`,
  `components/terminal.tsx`, `hooks/useTerminalSession.ts`,
  `lib/mentions.ts` (new), `lib/log.ts` (new), `lib/terminal.ts`,
  `lib/hooks.ts`, `lib/api.ts`, `lib/keymap.ts`, `lib/activeSession.ts` (new),
  `main.tsx`, `router.tsx`, `pages/ThreadPage.tsx`, `pages/UsagePage.tsx`,
  `routes/__root.tsx`, `index.css`.
- `crates/rally-desktop/src-tauri/src/`: `browser.rs`, `browser_agent.js` (new),
  `browser_mcp.rs` (new), `browser_listeners.rs`, `lib.rs`, `logging.rs` (new).

## Tests

- `npx tsc --noEmit` → exit 0 (after every round).
- `npm run build` → exit 0 (chunk-size advisory only).
- `cargo build --manifest-path src-tauri/Cargo.toml --profile fast-release` → exit 0.
- `cargo test --lib browser` (rally-desktop) → 18 passed, 0 failed, including
  the new `/proc` parsing, project-filter and component-wise path tests.
- Live protocol checks against the running server:
  - persistent PTY WebSocket: `attached` → `replay_complete` → binary output;
  - `takeover=true` on a second attachment closes the first (1006), while
    `takeover=false` is refused with 4404;
  - `GET /api/fs/find` with and without `location[directory]`;
  - `GET /api/experimental/usage/limits` returns `{ data: null }`.
- Agent bridge verified live: the MCP tools appeared in the agent catalog and
  `browser_read` reached the desktop shell (answered "Open a page in the browser
  first." with no guest open).

## Known limits

- Audio in the webview cannot work in the current launch namespace: the
  GStreamer plugin set has no `autoaudiosink` (neither the Fedora prefix nor the
  host provides it). Voice input also has no backend: the server's
  `experimental.voice.models` / `voice.session` endpoints are `not_implemented`
  stubs and the Voice settings page is a placeholder.
- Some Settings sections are still placeholders whose toggles persist nothing;
  notifications are real but not yet configurable from there.
- Tooltips, animations and popover placement need a human eye; the TUI-free
  PTY checks above cover behaviour, not appearance.
- Full `cargo test --workspace` is still blocked by the pre-existing failures
  listed in phase 79.
