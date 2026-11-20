# AGENTS.md — rally

Guidelines for agents (and humans) working on the rally project.

## Read first (project context)

`context.md` — the full picture: the original vision, design decisions,
current status, key files, roadmap. Read it before starting.

**Repo:** https://github.com/0xSSfL/rally (private, account `0xSSfL`).
**Main checkout:** `~/work/personal/rally`.

## Setup / how to continue

```
cd rally
cat AGENTS.md                  # these rules
git pull                       # get latest remote state
cargo test                     # run tests (currently 47 passing, 1 ignored)
cargo build --release && ./target/release/rally
```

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

1. Run `cargo test` — all tests pass.
2. Add a new completed phase entry to `PHASES.md`: the next free phase
   number, the functionality name, what was done, files changed, and the
   tests run + their results.
3. Commit everything in the worktree.
4. Push the branch: `git push -u origin feat/<feature-name>`.
5. Create a PR: `gh pr create -R 0xSSfL/rally --title "..." --body "..."`
   (one PR per feature).
6. Remove the worktree when done: `git worktree remove wt/<feature-name>`
   (after the PR is merged).

## Project overview

One fast TUI for all your coding agents (Rust + ratatui):

- Sessions: coding CLIs (opencode, codex, claude, custom) in local or SSH
  panes; API providers (OpenAI-compatible, opencode.json-style).
- Config: `~/.config/rally/` (`providers.json`, `machines.json`,
  `rally.json`); Machines seeded from `~/.ssh/config`.
- Files: `src/models.rs`, `src/app.rs`, `src/ui.rs`, `src/tui.rs`,
  `src/pty_session.rs`, `src/api.rs`, `src/config.rs`, `src/ssh_config.rs`,
  `src/providers.rs`, `src/util.rs`, `src/main.rs`.

See `PHASES.md` for the phase log and what's planned next.
