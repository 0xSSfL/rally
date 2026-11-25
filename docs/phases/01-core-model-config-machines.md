# Phase 1 — Core model, config, machines

**Done.**

- `src/models.rs`: `Provider` (Cli{command,env} | Api{base_url, api_key_env,
  model}), `Machine` (Local | Ssh), `SessionSpec`, `Session` runtime,
  `SessionStatus` (Running/Idle/Failed/Disconnected).
- `src/ssh_config.rs`: parse `~/.ssh/config` → machines (scrap, scraping,
  zsync, AI, vocallremote-*, ...).
- `src/providers.rs`: built-ins + user `providers.json` merge.
- `src/config.rs`: `~/.config/rally/{rally.json, providers.json,
  machines.json}`; default sessions = local CLI sessions for opencode/codex/claude.
- Tests: config roundtrip, providers merge, ssh parsing, ssh→machines mapping.
