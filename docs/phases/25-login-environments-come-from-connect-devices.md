# Phase 25 — Login environments come from Connect devices

**Done.** Merged into `main` via PR #26.

- Login environment list uses **Connect relay devices** as the source of
  truth instead of SSH hosts: `rally connect setup` reports installed agent
  CLIs (`harnesses`), the relay tracks presence (`last_seen`, refreshed on
  poll), and devices seen in the last 15 s show as online with agent counts.
- SSH machines are only a fallback when Connect is not configured.
- Mirror chats are tagged with the target device so they stay visible when
  that environment is selected; chat reconciliation never prunes mirrors.
- Test: `tests/connect_env_tests.rs` (devices are the env source, presence
  tracks `serve`). Full suite passing.
- After the engine swap, this code is preserved under `old-rally/` as a
  porting reference; the new engine still seeds environments from
  `~/.ssh/config`.
