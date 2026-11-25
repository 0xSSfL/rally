# Phase 30 — Next (planned, not started)

The engine is now rally's own agent (see `context.md` for the architecture).
Pick the next item when you continue — in priority order:

1. **Agent-CLI presence check + startup notice.** rally already resolves
   `opencode` / `codex` / `claude` / `rally` with `which`
   (`crates/rally/src/commands/connect.rs`, `local_harnesses`) to advertise them
   to the relay, but it never tells the *user* one is missing. Add a startup
   check that surfaces a notice naming the missing CLI and the install hint —
   the server case matters most, where a silent absence looks like a broken
   agent. Should not nag: remember a dismissal per machine and CLI.
2. **A Claude Code transcript importer.** Phase 29 detects `~/.claude/projects`
   and reports "nothing to import" without a parser; `crates/rally-core/src/
   claude_agent/` already reads those files for display, so the mapping to
   `session_v2`/`session_message` is the next piece. Also add the TUI's
   keybind for `session.import` to `keymap/defs.rs`.
3. **Opt-in import of opencode's provider config.** rally does not read
   `~/.config/opencode/opencode.json`, so providers and keys declared there must
   be re-added through `/connect`. Add an explicit, user-initiated one-time read
   of that file to seed providers — reading config only, never its data dir,
   never writing back.
4. **Teams/architect** — spawn several agents (mixed machines, mixed providers)
   from a team definition to work in parallel on one project. Cross-provider
   subagents already work per call (`subagent.rs`); this is the multi-agent
   orchestration on top.
5. **Status refresh polish** — heartbeat/`Disconnected` handling for relay
   devices in the login picker and panel.
6. **Docs polish** — README improvements.

---
### How we validated (Phase 28)

- `cargo test --workspace --no-fail-fast` with
  `TMPDIR=/var/tmp/rally-tmp` (outside `$HOME` — see the note above) and
  `CARGO_TARGET_DIR` off the tmpfs.
- Remaining failures are environmental only, listed above: `rally-codemode`
  libm last-digit and tzdata cases.
- `cargo check -p rally --all-targets` clean.
