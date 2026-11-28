# Phase 67 — Codex uses the account's live model list

A ChatGPT/Codex sign-in no longer guesses which models it can use from model-id version strings.
Like Codex, rally asks OpenAI for the account's allow-list and treats that answer as the truth.

- `GET https://chatgpt.com/backend-api/codex/models?client_version=<rally version>`, with the OAuth
  access token and `chatgpt-account-id`, fetched under a Codex sign-in. `client_version` is mandatory:
  the server filters by `minimal_client_version` and rejects a missing value. 5 s timeout, the
  process-wide 10-minute `SharedCache`, a forced fetch on `credential.switched`, and a bundled capture
  of the response (`assets/codex/models.json`) before the first fetch or when it fails.
- `rally_ai::catalog::codex_models` decodes the response into `CodexCatalog` / `CodexModel`, sorted by
  `priority`, with unique non-empty slugs and `visibility` `list`/`hide` enforced. `CodexCatalog::bundled`
  parses the trimmed 12-model asset (10 visible, 2 hidden).
- `OpenAi` carries `models: Option<Arc<CodexCatalog>>`. Under `SignIn::Codex` a model is enabled iff its
  row id is a visible slug, or `<slug>-<mode>` where the entry advertises that speed tier (`-fast`
  survives; `-flex`, `-pro`, `-ultrafast` don't). Entries take the catalog's `display_name` and window
  (`context_window`, input = `context * effective_context_window_percent / 100`) and have their cost
  zeroed. Visible slugs missing from models.dev are added. `reasoning.mode == "pro"` and the
  `gpt-image-2`-only image rule are unchanged. `OpenAiContextCaps` leaves Codex alone, so it cannot
  overwrite the catalog's window; token sharing keeps its own `FALLBACK_MODELS` and plan caps.
- The Codex browser sign-in scope now matches Codex's current value:
  `openid profile email offline_access api.connectors.read api.connectors.invoke`.

Files changed: `crates/rally-ai/src/catalog/codex_models.rs` (new), `assets/codex/models.json` (new),
`crates/rally-ai/src/catalog/{mod,openai}.rs`, `crates/rally-ai/src/credentials/flows/codex.rs`,
`crates/rally-core/src/openai.rs`, `crates/rally-core/src/{models,plugins}.rs`,
`crates/rally-core/tests/codex_model_list.rs` (new), the OpenAI catalog/sign-in/flow tests,
`docs/spec/05-ai-providers.md`.

Tests: `cargo test -p rally-ai`, `cargo test -p rally-core`, and the full
`TMPDIR=/tmp/rally cargo test --workspace --no-fail-fast` suite — all green.
