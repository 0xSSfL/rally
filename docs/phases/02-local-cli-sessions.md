# Phase 2 — Local CLI sessions (pty + emulation)

**Done.**

- `src/pty_session.rs`: `spawn_cli_session` — portable-pty, reader thread,
  vt100 emulator (2000-row scrollback), writer, master for resize.
- Remote sessions spawn `ssh -tt host 'cd <cwd>; exec <cmd>'`.
- UI renders the terminal bottom-aligned; typing goes to the pane.
- Tests: shell quoting, ssh args, remote command building, pty spawn +
  screen readback ("rally-ok"), exit-status polling, missing-binary failure.
