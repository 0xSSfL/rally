# Phase 7 — Import opencode.json providers (API providers from opencode)

**Done.**

- `src/providers.rs`: `import_opencode_providers_from_text` — parse the
  opencode provider map (`~/.config/opencode/opencode.json`): entries with
  `settings.baseURL` + env var (`env[0]`) become rally API providers
  (`ProviderKind::Api`). Model = `settings.model` or first of `models`
  keys. Providers without env/baseURL/model are skipped.
- `src/providers.rs`: `import_opencode_providers` — reads the file.
- `src/config.rs`: `Rally::load_at` merges imported providers; rally's own
  `providers.json` still wins on id conflicts.
- Tests: `providers.rs` unit tests — parser: imports (baseURL+env+model),
  skips (no env / no baseURL / no model / invalid JSON / empty).
- Tests: `cargo test` — 24 passing (8 unit + 4 app + 5 config + 3 pty +
  4 ssh_config).
- Note: rally calls `<base_url>/chat/completions`; opencode's baseURLs are
  OpenAI-compatible, so they work as-is.
