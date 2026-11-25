# Phase 26 — Persistent left panel + prefix keys (feat/rally-ui)

Retrofitted the TUI with a persistent left panel and leader-key navigation.
This replaces the old floating/right sidebar overlay.

- **Environment model** — `crates/rally-tui/src/context/environment.rs`:
  local machine + machines parsed from `~/.ssh/config` (wildcards skipped),
  exposed on `AppContext` with `active_machine()` / `set_active_machine()`.
- **Sidebar sections** — Environments + Sessions (active rows marked) added
  above the existing Session/Context/MCP/LSP/Diff sections in `sidebar.rs`.
- **Left layout** — `panel_layout()` splits the terminal into a fixed 42-col
  left panel + main pane; used by both `SessionView` and `HomeView`, so the
  panel is visible from launch (the earlier build only had it in sessions).
- **Click routing** — clicking an environment switches it; clicking a session
  opens it (`app.rs` matches on `SidebarRow`).
- **Prefix keys** — `ctrl+b` added as a second leader trigger (alongside the
  existing `ctrl+x`); `?` opens help. Reused the existing leader system rather
  than adding duplicate state.
- **Docs** — README "Left panel & prefix keys"; design + plan in
  `docs/superpowers/`.
- Files changed: `context/environment.rs` (new), `context/mod.rs`,
  `context/app_context.rs`, `components/sidebar.rs`, `components/session.rs`,
  `components/home.rs`, `components/mod.rs`, `app/app.rs`, `README.md`.
- Tests: `cargo test --workspace` — all pass except a pre-existing parallel
  env-var race in prompt tests (single-threaded: 16/16 pass). New tests:
  environment parsing, sidebar sections, panel layout/click routing, home
  panel, prefix helpers.
- Release build clean (`cargo build --release`); startup ~8 ms.
- Validated by the human, then committed and pushed as PR #25.
