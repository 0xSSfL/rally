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
cargo test                     # run tests (currently 49 passing, 1 ignored)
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

**Keep development local until the human validates.** Do NOT commit, push,
create a PR, or merge before the human has tested and approved the result.

1. Run `cargo test` — all tests pass.
2. Add a new completed phase entry to `PHASES.md`: the next free phase
   number, the functionality name, what was done, files changed, and the
   tests run + their results.
3. **Build the release binary**: `cargo build --release`. Tell the human the
   exact path (`wt/<feature-name>/target/release/rally`) and wait for them
   to test it. Do not push anything at this point.
4. **Only after the human says it's good**: commit everything in the
   worktree, then push the branch
   (`git push -u origin feat/<feature-name>`).
5. Create the PR: `gh pr create -R 0xSSfL/rally --title "..." --body "..."`
   (one PR per feature) — still only after validation.
6. Merge the PR (after it passes review/CI), then remove the worktree:
   `git worktree remove wt/<feature-name>`.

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
