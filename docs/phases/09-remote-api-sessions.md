# Phase 9 — Remote API sessions (API chats run on SSH machines)

**Done.**

- `src/api.rs`: `stream_chat` takes an `emit: impl FnMut(ApiChunk)` callback
  instead of a channel; added `run_api_relay(base_url, model, key_env)` —
  the relay used on machines (reads one message per line from stdin,
  runs the chat on the machine, prints streamed tokens to stdout).
- `src/pty_session.rs`: extracted `spawn_in_pty(argv, cwd, env, label)`;
  added `spawn_remote_api_session(ssh, api_config)` — spawns
  `ssh -T host rally api-relay --base-url <base_url> --model <model>
  --key-env <api_key_env>`.
- `src/app.rs`: `create_session` / `load_runtime_sessions` — a session is
  a remote API session when `provider.kind == Api && !machine.is_local()`;
  keys route to the ssh pane (the relay); status = process status.
- `src/main.rs`: `rally api-relay` subcommand (usage: `--base-url`,
  `--model`, `--key-env`).
- Tests: same suite (24 passing).
- Functional check: against a mock OpenAI-compatible server —
  `rally api-relay --base-url http://127.0.0.1:8123/v1 --model m --key-env
  FAKE_TEST_KEY` streamed the SSE reply ("hi from relay") back from the
  server.
- Note: rally must be installed on the machine (it runs there); the key
  env var must exist on the machine (the HTTP call happens there).
