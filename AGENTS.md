# AGENTS.md — rally

Guidelines for agents (and humans) working on the rally project.

## Read first (project context)

`context.md` — the full picture: the original vision, design decisions,
current status, key files, roadmap. Read it before starting.

**Repo:** https://github.com/0xSSfL/rally (private, account `0xSSfL`).
**Main checkout:** `~/work/personal/rally`.

## Rule: rally owns its data (never share another tool's storage)

This is the requirement that decides most design questions, so it comes before
everything else:

- rally reads and writes only its own directories: `~/.config/rally/`,
  `~/.local/share/rally/`, `~/.local/state/rally/`, `~/.cache/rally/`
  (`crates/rally-util/src/global.rs`, `APP = "rally"`).
- rally **never** opens, migrates or writes another tool's data: not
  opencode's database, not `~/.config/opencode/`, not `~/.local/share/opencode/`.
  If a feature needs another tool's history, it is an explicit, opt-in,
  read-only import — never a shared file.
- Reading another tool's *config* to seed providers is likewise opt-in and
  read-only; it never writes back.

rally owns its provider/model config: `~/.config/rally/rally.json` (or
`rally.jsonc`) is the file it reads first and the **only** file it writes.
`opencode.json` / `opencode.jsonc` are kept as read-only fallback names so an
upstream-format config can be imported; rally never writes back to them.

Other upstream-compatible **names and formats** are intentional and must be
kept: `.opencode/`, `OPENCODE_*`, the `opencode.db` *filename* (inside rally's
own data dir), `@opencode/ai/providers/*`, and `opencode` in the version line
and HTTP headers. They are compatibility surfaces, not a licence to touch
upstream's storage.

## Rule: the product shape

rally is its own agent over many providers, and every one of these must keep
working: opencode / opencode-go (Zen, including the free models), the opencode
console sign-in, ChatGPT/Codex, Claude, models.dev's long tail, local runtimes,
and user-declared OpenAI-compatible endpoints. The user switches models per
session, and one model can dispatch another provider's model as a subagent.
`context.md` records the architecture — keep it current when this changes.

## Setup / how to continue

```
cd rally
cat AGENTS.md                  # these rules
git pull                       # get latest remote state
cargo test --workspace         # the whole suite (see "Running the tests")
cargo build --release -p rally && ./target/release/rally
```

### Running the tests

The suite is large and a few tests copy the built binary into the temporary
directory, so `cargo test` needs room. On a machine whose `/tmp` is a small
tmpfs, point `TMPDIR` at a real filesystem:

```
TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast
```

Build artifacts are also large (a debug binary is ~340 MB), so keep them off
the same tmpfs: `CARGO_TARGET_DIR=$HOME/.cache/rally-target`.

Keep `TMPDIR` **outside** your home directory. Config discovery walks up from
the project directory to the filesystem root, so a temp directory under `$HOME`
makes your real `~/.opencode` a discovered ancestor and breaks the tests that
assert on the discovered set (and would mean touching real opencode data).

Tests run the binary with an isolated `HOME`, `XDG_*` and a plain system
`SHELL` (`crates/rally/tests/common/mod.rs`), so a `SHELL` that resolves its
binary relative to `HOME` (a wrapper script such as `~/.local/bin/zsh`) does
not break them.

## Rule: keep everything documented (continuity)

Everything we work on is documented in the repo so the project can be
continued from any machine or place:

- `PHASES.md` — the phase log (one completed entry per functionality, with
  files changed and tests done; plus the "Next" roadmap).
- `AGENTS.md` — workflow rules (this file).
- `README.md` — user-facing docs.

Each functionality finishes with a phase entry before its PR is merged.

## Rule: work in a worktree

Before making changes, create a worktree inside the project:

```
git worktree add wt/<feature-name> -b feat/<feature-name>
cd wt/<feature-name>
```

- Work in `wt/<feature-name>` — the branch `feat/<feature-name>` starts
  there and carries the work.
- Worktrees live in `wt/` and are ignored (see `.gitignore`).

## Rule: when you finish a functionality

**Keep development local until the human validates.** Do NOT commit, push,
create a PR, or merge before the human has tested and approved the result.

1. Run `cargo test --workspace` — all tests pass (see "Running the tests" for `TMPDIR`).
2. Add a new completed phase entry to `PHASES.md`: the next free phase
   number, the functionality name, what was done, files changed, and the
   tests run + their results.
3. **Build the release binary**: `cargo build --release -p rally`. Tell the
   human the exact path (with `CARGO_TARGET_DIR` set, that is
   `$CARGO_TARGET_DIR/release/rally`; otherwise
   `wt/<feature-name>/target/release/rally`) and wait for them to test it. Do
   not push anything at this point.
4. **Only after the human says it's good**: commit everything in the
   worktree, then push the branch
   (`git push -u origin feat/<feature-name>`).
5. Create the PR: `gh pr create -R 0xSSfL/rally --title "..." --body "..."`
   (one PR per feature) — still only after validation.
6. Merge the PR (after it passes review/CI), then remove the worktree:
   `git worktree remove wt/<feature-name>`.

## Project overview

A coding agent in Rust: a CLI, a TUI, a local API/web server, and a
self-hosted relay for reaching your other machines. A Cargo workspace of 18
crates:

- `crates/rally` — the binary: CLI (`src/cli/`), commands
  (`src/commands/`), `run`/`serve`/TUI entry points, login picker.
- `crates/rally-tui` — the terminal interface (sessions, editor, panels).
- `crates/rally-backend`, `rally-server`, `rally-schema`, `rally-storage`,
  `rally-core` — the API surface: sessions, events, jobs, the SQLite store.
- `crates/rally-ai`, `rally-tools`, `rally-mcp`, `rally-plugin`,
  `rally-codemode`, `rally-config` — models, tools, MCP servers, plugins,
  config loading.
- `crates/rally-connect` — the Connect feature: `rally connect
  setup|devices|share|launch|poll` and `rally relay`, with file sharing that
  travels through the relay (no SSH).
- `crates/rally-tunnel`, `rally-persistent-pty`, `rally-git`, `rally-util` —
  support: tunnels, the shell daemon, Git helpers, shared utilities.

Data lives in `~/.local/share/rally` (or `$XDG_DATA_HOME/rally`), config in
`~/.config/rally` (or `$XDG_CONFIG_HOME/rally`). Provider/model config lives in
`rally.json` / `rally.jsonc`; `opencode.json[c]` is a read-only fallback. Other
upstream-compatible surfaces keep their names on purpose: `.opencode/`,
`OPENCODE_*` variables, `opencode.db` and the HTTP API. See `docs/USAGE.md`
for the commands and `PHASES.md` for the phase log.
