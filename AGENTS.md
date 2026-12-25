# AGENTS.md - Rally

Guidelines for agents and humans working on Rally.

## Repository

- Public repository: https://github.com/0xSSfL/rally
- Read `README.md`, `docs/BUILDING.md`, and the relevant crate documentation
  before making changes.

## Data ownership

Rally reads and writes only its own directories:
`~/.config/rally/`, `~/.local/share/rally/`, `~/.local/state/rally/`, and
`~/.cache/rally/`. It must never open, migrate, or write another tool's
storage. Imports from other tools are explicit, opt-in, and read-only.

Upstream-compatible names and formats (`.opencode/`, `OPENCODE_*`,
`@opencode/ai/providers/*`, and compatibility version/header surfaces) are
intentional compatibility surfaces. Rally's own database is `rally.db` in its
own data directory.

## Working rules

- Keep changes focused and split work by file ownership when parallelizing.
- Add or update tests for behaviour changes.
- Verify the TUI in a real PTY/tmux session for key, pane, session, or
  terminal changes; unit tests alone are not interface proof.
- Keep scratch/test homes isolated from real user config and data.
- Never commit secrets, credentials, personal data, private infrastructure
  details, or generated build artifacts.

## Build and test

```sh
cargo test --workspace --no-fail-fast
cargo build --release -p rally
./target/release/rally --version
```

The desktop GUI is a standalone Tauri crate under `crates/rally-desktop`;
see `docs/BUILDING.md` for its system dependencies.
