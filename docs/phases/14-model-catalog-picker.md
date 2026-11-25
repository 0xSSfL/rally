# Phase 14 — Model catalog + picker (rally-style)

**Done.**

- New `src/catalog.rs` — rally's model catalog: `ModelInfo`
  (`id`, `name`, `provider`, `description`), a `Default` choice meaning "use the
  model configured in the CLI", 5-minute TTL, stale-while-revalidate, 30-second
  retry after failure, bounded `opencode models` discovery (metadata only).
  `all_models()` gives one flat list across every provider.
- `src/models.rs`: `SessionSpec.model: Option<String>` — per-chat override,
  backwards-compatible with existing `rally.json`.
- `src/app.rs`: `ctrl+p` model picker (one list for all providers); wizard now
  has a **model** step (machine → agent → model → cwd); picking a model persists
  it and respawns the focused CLI session so the override takes effect.
- `src/pty_session.rs`: applies the override per run — `OPENCODE_CONFIG_CONTENT`
  for opencode (never edits the user's config), `--model` for codex/claude.
- `src/ui.rs`: sidebar shows the chat's model; wizard model step; centered
  model picker overlay; sidebar hints split so they fit 30 columns.
- `tests/model_tests.rs`: 5 tests (catalog/default, real opencode discovery
  ignored smoke test, config roundtrip, ctrl+p switch + persistence, render).
- Tests: `cargo test` — 35 passing (30 + 5).
- Live check: `opencode models` discovery returned 17 models.
