# Rally TUI — persistent left panel (short design)

## Intent
Make Rally's TUI a one-window, multiplexer-style app: a **persistent left panel**
and a pane area on the right. Rally has a dual role:
- **Rally is an agent** — its own chat engine and terminal; its sessions are
  first-class and open by default.
- **Rally hosts other agents** — like Herdr, it can run other CLIs in panes,
  detect them, and show their state. Rally is not just a host; it does work too.

This phase builds the left panel and Rally's own agent/chat. Hosting other
agents is the **next phase** (PTY panes + detection + session resume hooks),
so this phase stays fast and focused.

## Current state
- The TUI already has a `Sidebar` component, but it floats over the **right**
  side and shows details of the current session (Session / Context / MCP / LSP /
  Todos / Diff), not a list of sessions.
- Sessions live in `Context.session.sessions` (`HashMap<String, Session>`) with
  `title`, `updated_at`, and `SessionStatus` (`Idle` / `Running` / `Retrying`).
- Routing is `Home | Session { session_id } | Settings | Help`.
- Keybind registry owns named actions; `sidebar_toggle` is `ctrl+s`.

## Goals
- Left panel always visible (toggleable), width ~30 columns, showing:
  - header `Rally`,
  - environments section: machines from `~/.ssh/config` (+ local), each with
    reachable/offline status; selecting one switches the active environment,
  - session rows: status icon + title, active row highlighted,
  - footer with key hints,
  - the current session's detail sections (existing `Sidebar` content) move
    into the panel below the session list or stay accessible via a toggle.
- Selecting a session row opens it in the right pane (`Route::Session`).
- New session (`ctrl+n`) keeps working via the existing session creation path.
- Prefix mode `ctrl+b` with at least: `n` new session, `s` switch/focus panel,
  `x` close session, `?` help.

## Non-goals (this phase)
- No opencode/codex chat detection or management yet (next phase).
- No split panes, no SSH/server management, no GUI.
- No change to the model/API backend.

## Constraints
- Herdr (`/tmp/sources/herdr`) is a reference for the left panel, session rows,
  status icons and prefix navigation. Copying useful UI patterns/code is
  allowed. Do **not** add Herdr as a dependency or vendor its crates; the
  result is Rally's own ratatui code.
- Speed is a hard requirement: measure TUI startup before/after; no new heavy deps.
- Keep ratatui rendering pure; no state mutation in render.
- Reuse existing `Sidebar`, `SessionView`, keybind registry where possible.

## Approaches
1. **Retrofit current TUI (chosen).** Add a session-list section to the existing
   `Sidebar`, render it as a persistent left column in `SessionView`, and add
   prefix-mode actions. Smallest change, keeps one app and stays fast.
2. **New multiplexer shell component.** Build a separate layout/state manager and
   port panels into it. Cleaner long-term but larger and slower to ship.
3. **Port Herdr's layout/state code.** Rejected: large rewrite, different
   architecture, conflicts with speed priority.

## Implementation sketch
- `sidebar.rs`: add a `sessions` section at the top with rows from
  `session_ctx.sessions`, sorted by `updated_at` desc; status icons from
  `SessionStatus`; mark current session. Keep existing detail sections below.
- `session.rs`: replace the right-side overlay with a left-side persistent panel
  using `Layout` horizontal split `[Length(SIDEBAR_WIDTH), Min(1)]`; keep the
  existing `floating` mode for narrow terminals only if needed.
- `app.rs` / `keybind.rs`: add `prefix mode` state (bool + pending key), register
  `prefix` = `ctrl+b`, and actions `prefix.new`, `prefix.focus_panel`,
  `prefix.close`, `prefix.help`. Row selection in the panel: Up/Down when panel
  focused, Enter opens session.
- Tests: ratatui `TestBackend` render test asserting the panel is on the left,
  session rows present, active row highlighted; key tests for prefix actions
  and session switching.

## Left to the builder
- Exact icon glyphs and width are my call unless you say otherwise.
- Whether detail sections stay in the panel or behind a toggle: I'll keep them
  in the panel below the list, scrollable.
