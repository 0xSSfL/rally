# Phase 22 — Login screen: logo banner + environment checker + provider picker

**Done.**

- Copied the `0xSSfL` ASCII logo from the dwm dotfiles into the project at
  `assets/0xSSfL.txt` (no external path dependency).
- New `src/environment.rs` — checks every configured machine in parallel
  (3 s bound): local is always reachable; SSH hosts get a BatchMode `ssh true`
  test. For each reachable machine, detects which CLI providers are installed
  (`command -v` locally; remote `for c in …; do command -v "$c"; done`).
- `App::begin_login()` starts the flow; `Mode::Startup` renders the logo plus
  the environment list (with agent counts / offline), then a provider list.
  `enter` on an environment "connects" (sets `active_machine`) and shows its
  providers; `enter` on a provider sets `active_provider` and opens the chats.
- `visible_indices()` now filters by both environment and provider, so the
  sidebar shows the chats for the provider you selected.
- `tests/startup_tests.rs`: 3 tests (flow selects env → provider, provider
  filter, login screen renders logo). `src/environment.rs` has 3 unit tests.
- Tests: `cargo test` — 55 passing, 1 ignored.
