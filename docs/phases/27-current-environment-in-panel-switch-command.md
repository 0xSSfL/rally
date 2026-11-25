# Phase 27 — Current environment in panel + switch command (feat/rally-ui)

- **Current env only** — the left panel no longer lists every machine. The
  `Environment` section at the top shows a single row: the machine Rally was
  entered with. Inactive machines are not rendered.
- **Switch command** — `/env` (aliases `/environment`, `/machine`) and the
  `ctrl+b` → `e` leader key open a new `EnvironmentSelectDialog`. Up/Down move,
  Enter applies via `AppContext::set_active_machine`, Esc cancels. Pickers are
  built from the same `EnvironmentContext` machines as before, so no new config
  source was introduced.
- Files changed: `components/sidebar.rs`, `components/dialogs/environment_select.rs`
  (new), `components/dialogs/mod.rs`, `components/mod.rs`, `command.rs`,
  `app/app.rs`, `README.md`, plus tests.
- Tests: new `sidebar_shows_only_current_environment`, `environment_switch_tests`
  (3 tests) — all pass. Full suite passes except the pre-existing timing-flaky
  prompt autocomplete test `tab_autocomplete_uses_first_candidate`, which also
  poisons the test mutex and cascades into two more failures.
- Build: release build verified by the human; committed and pushed as PR #25.
