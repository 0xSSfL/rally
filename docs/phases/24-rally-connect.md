# Phase 24 — Rally Connect (relay, identity, E2E, headless tasks, TUI mirrors)

**Done.** Validated by the human.

- `src/connect/`: identity (GitHub via `gh api user`), crypto (X25519 + AES-GCM),
  self-hosted relay (HTTP, per-account device registry, encrypted frames),
  client (ureq), config (`~/.config/rally/connect.json`), headless `serve`,
  CLI (`rally connect setup|devices|launch|poll`, `rally serve`), and a
  background mirror poller.
- TUI: `ctrl+shift+c` opens the "Run on" device picker; type a prompt, `enter`
  launches the task on the chosen computer. The remote task appears in the
  sidebar as a mirror chat marked `↗`, with streamed output + done/failed.
- Full pipeline verified: two devices under one GitHub account, a task launched
  from the laptop ran on the server via `opencode run`, and the output (`PONG`)
  streamed back encrypted through the relay.
- Design: `docs/superpowers/specs/2026-11-20-rally-connect-design.md`.
- Tests: `cargo test` passing; `tests/relay_tests.rs` (register/devices/encrypted
  roundtrip) and `tests/pipeline_tests.rs` (full launch → remote run → stream).
- After the engine swap in Phase 25, this code is preserved under
  `old-rally/src/connect/` as a porting reference; it is not part of the new
  engine binary yet.
