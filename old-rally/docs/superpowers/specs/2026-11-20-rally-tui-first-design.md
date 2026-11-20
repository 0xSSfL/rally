# Rally — TUI first, GUI later (short design)

## Intent
Build Rally as a single agent/CLI whose first interface is a TUI ported from the
Rally engine codebase. A GUI is a later, separate frontend — not part of this
work.

## What ships in this phase (TUI)
- Rally is the **default agent**: launch opens a Rally chat composer.
- Keep the **left panel** (sidebar/session list).
- Add the **environment checker**: machines from `~/.ssh/config`, reachable /
  offline, pick one to switch where chats run.
- Sidebar groups chats by source: **Rally**, **opencode**, **codex**.
  Selecting a chat resumes that agent; typing in a Rally chat uses Rally's
  configured model backend.
- Rally can connect to model backends: OpenAI-compatible APIs (OpenAI, CentAI)
  or opencode as a gateway. One agent, multiple backends — no separate
  provider picker.
- Keep the copied engine sources branded as Rally (names, UI strings, config),
  keeping its MIT attribution.

## Explicitly not now
- No GUI / web frontend.
- No new provider types beyond the backends above.
- No commit or push until the human tests and approves the local binary.

## Constraints
- Work inside `wt/rally-ui`; the copied project is
  `engine/`.
- Rust/ratatui/crossterm; keep the existing left-panel layout from
  the engine where possible.
- Keys/env/secrets stay out of config JSON; reuse file/env resolution.

## GUI later
A future phase can add a GUI frontend (e.g. Tauri/egui) over the same chat
engine and state model. This phase keeps the engine/UI boundary clean enough
for that, but builds no GUI code.
