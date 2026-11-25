# Phase 34 — rally.json becomes rally's primary provider/model config (feat/ocd-replace)

**Done.** The user's requirement: "the provider & models they need to be rally.json bro". rally now owns
`~/.config/rally/rally.json` for provider/model config; `opencode.json` / `opencode.jsonc` stay as
read-only upstream-format fallbacks and are never written.

- `crates/rally-config/src/discovery.rs`: `NAMES` is now primary-first
  `["rally.json", "rally.jsonc", "opencode.json", "opencode.jsonc"]`. Added `LOAD_ORDER`
  (`["opencode.json", "opencode.jsonc", "rally.json", "rally.jsonc"]`) because folds let the last
  document win — a rally file therefore outranks a fallback; `.jsonc` still outranks `.json`.
  Added `WRITE_NAME = "rally.json"`. Project-walk discovery now covers all four candidates.
- `crates/rally-config/src/load.rs`: `load_directory` folds in `LOAD_ORDER`; `update_shell` writes
  only `rally.json` (preserving comments) and leaves opencode files untouched.
- `crates/rally-config/src/policy.rs`: updater policy list now ends with `rally.json` / `rally.jsonc`
  (last decodable wins), after `config.json` and the opencode fallbacks.
- `crates/rally/src/commands/mcp.rs`: `resolve_config_path` checks rally names first (including
  `.opencode/rally.json[c]`) and defaults to `rally.json`; also covers `rally plugin add/remove`.
- `crates/rally-tui/src/app/provider_add.rs` (+ comments in `app/integration.rs`): the custom-provider
  form writes `providers.<id>` to `<config>/rally.json`; the foreign-config hint still only reads
  opencode's directory. `crates/rally-mcp/src/cli.rs`: auth hint names `rally mcp add` / `rally.json`.
- Tests: `rally-config/tests/config.rs` — updated the watch-name expectation and the shell-write
  test (now also asserts an opencode file is untouched), added
  `rally_config_is_primary_and_opencode_files_are_read_only_fallbacks`;
  `rally-backend/tests/api.rs` — the patch-config assertion now reads `rally.json`.
- Docs: `AGENTS.md`, `README.md`, `context.md`, `docs/USAGE.md` (new section),
  `docs/ENVIRONMENTS.md`, `PHASES.md`, `crates/rally-config/README.md`,
  `crates/rally/README.md`. Other compatibility surfaces (`OPENCODE_*`, `.opencode/`,
  `opencode.db` filename) remain unchanged.
- Tests run: `CARGO_TARGET_DIR=$HOME/.cache/rally-target TMPDIR=/var/tmp/rally-tmp cargo test -p
  rally-config --lib` — 156 passed, 0 failed. The same command without `--lib` — 208 passed across
  all targets (lib 156, cli 17, config 34, instruction_fallback 1, doc-tests 0), 0 failed.
- NOT committed/pushed — pending human validation.
