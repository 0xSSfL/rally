# Phase 11 — Remote shell environment (agents on servers)

**Done.**

- `src/pty_session.rs`: remote CLI sessions now run through a login shell:
  `ssh host "bash -lc '<cd …; exec cmd>'"`. Previously `ssh host
  'cd …; exec cmd'` ran a non-interactive, non-login shell, so `~/.profile`
  was not sourced and agents installed in `~/.local/bin` /
  `~/.opencode/bin` were "not found" (reproduced on `scraping`:
  `exec: codex: not found`; with `bash -lc` it resolves and runs).
- Note: shell functions/aliases from `.bashrc` are not loaded; put extra
  flags in the provider `command` explicitly.
- Tests: `cargo test` — 25 passing (9 unit + 4 app + 5 config + 3 pty +
  4 ssh_config).
- Verified on `scraping` inside a real pty: `codex --version` and
  `opencode --version` both work through the exact command rally builds.
