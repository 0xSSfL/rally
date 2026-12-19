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
  upstream's database, not `~/.config/opencode/`, not `~/.local/share/opencode/`.
  If a feature needs another tool's history, it is an explicit, opt-in,
  read-only import — never a shared file.
- Reading another tool's *config* to seed providers is likewise opt-in and
  read-only; it never writes back.

rally owns its provider/model config: `~/.config/rally/rally.json` (or
`rally.jsonc`) is the file it reads first and the **only** file it writes.
`opencode.json` / `opencode.jsonc` are kept as read-only fallback names so an
upstream-format config can be imported; rally never writes back to them.

Other upstream-compatible **names and formats** are intentional and must be
kept: `.opencode/`, `OPENCODE_*`, `@opencode/ai/providers/*`, and `opencode` in
the version line and HTTP headers. They are compatibility surfaces, not a
licence to touch upstream's storage. rally's own database is `rally.db`, in
rally's own data directory.

Those surfaces are code, not copy. Apart from them, rally's own documentation
and user-facing text say **upstream** for the tool rally is compatible with and
**rally** for itself — never another tool's brand.

## Rule: the product shape

rally is its own agent over many providers, and every one of these must keep
working: opencode / opencode-go (Zen, including the free models), the OpenCode
console sign-in, ChatGPT/Codex, Claude, models.dev's long tail, local runtimes,
and user-declared OpenAI-compatible endpoints. The user switches models per
session, and one model can dispatch another provider's model as a subagent.
`context.md` records the architecture — keep it current when this changes.

## Rule: orchestrate, never work in the main session

The main session is the orchestrator: it talks to the human, understands the
work, decides the plan, and dispatches subagents. It does not implement.

- **One task → one subagent.** Several independent tasks → several subagents,
  launched in parallel in the same turn. Never serialize work that could run
  side by side.
- **Every brief is self-contained**: the files it owns, the exact behaviour or
  signature wanted, what it must not touch, and the command that proves it
  (`cargo test -p <crate>`). A subagent that has to guess the requirement will
  guess wrong.
- **Split by file ownership.** Two subagents must never edit the same file in
  the same round. When one task depends on another's output, send a follow-up
  to the existing subagent session instead of starting a new one.
- **Review, then verify.** The main session reads what the subagents produced
  and runs the workspace suite as a whole-project check; it does not redo their
  work. Fixes go back to the owning subagent.
- **The conversation stays in the main session**: clarifying the request,
  choosing between designs, resolving a conflict between two agents, and the
  final report to the human.
- Reading code to write a brief is allowed — that is orchestration. Changing
  files, building, and running a task's implementation is not.

## Rule: verify the TUI in a tmux session

Unit tests prove the code; a real PTY proves the interface. For any change to
keys, panes, sessions or terminal handling, launch the built binary in a
detached tmux session in a scratch project directory, drive it with
`tmux send-keys`, and capture the pane before and after:

```
tmux new-session -d -s rally-probe -x 180 -y 48 \
  "cd /var/tmp/rally-probe && /path/to/rally --standalone"
tmux send-keys -t rally-probe C-x t      # adjust to the configured leader
tmux capture-pane -p -t rally-probe
tmux kill-session -t rally-probe
```

Keep the scratch directory outside `$HOME` so config discovery cannot pick up
real config from an ancestor. Clean up both the tmux session and any test
session it created in the database. A key press alone is not evidence: assert
on the rendered screen, on where typed text lands, or on a file a command in
the terminal pane created.

tmux rewrites or swallows some keystrokes — `ctrl+tab` arrives as a plain Tab,
and a tmux prefix bound to `C-Space` swallows `ctrl+space`. For those, the
`on_key` regression tests in `rally-tui` are authoritative; if the live
behaviour needs checking, drive a real terminal outside tmux instead.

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

Build artifacts stay in the default `./target`. Do **not** point
`CARGO_TARGET_DIR` somewhere else: the checkout is on a real filesystem, and a
second location is a second cold cache — the build you just did is invisible to
the next one, and `./target/release/rally` keeps a stale binary nobody notices.
One tree, one cache, no environment variable.

Keep `TMPDIR` **outside** your home directory. Config discovery walks up from
the project directory to the filesystem root, so a temp directory under `$HOME`
makes your real `~/.opencode` a discovered ancestor and breaks the tests that
assert on the discovered set (and would mean touching real upstream data).

Tests run the binary with an isolated `HOME`, `XDG_*` and a plain system
`SHELL` (`crates/rally/tests/common/mod.rs`), so a `SHELL` that resolves its
binary relative to `HOME` (a wrapper script such as `~/.local/bin/zsh`) does
not break them.

## Rule: keep everything documented (continuity)

Everything we work on is documented in the repo so the project can be
continued from any machine or place:

- `docs/phases/NN-slug.md` — the **record**: one file per change, holding the
  full entry (what was done, files changed, tests run with their results).
- `AGENTS.md` — workflow rules (this file).
- `README.md` — user-facing docs.
- `context.md` — the project's architecture and status.

Each functionality finishes with a `docs/phases/NN-slug.md` entry before its PR
is merged.

**There is no phase index, deliberately.** `PHASES.md` used to hold one table
row per phase, appended at the end of the table. With several agents working
different tasks at once that table was the project's worst merge-conflict
magnet: every branch appended at the same spot, and every merge or rebase
forced a manual renumber of the later branch (it happened three times on one
branch in a single afternoon — 57, then 60, then 64, each time against a `main`
that had moved). It cost a rebase and a hand-edit per landing, and bought
nothing that `git log --oneline` and the detail files did not already say.

- **Write one file, never a shared one.** A change writes
  `docs/phases/NN-slug.md` and nothing else in `docs/`. Two branches writing
  `NN-different-slugs.md` never conflict, because the filenames differ.
- **The number is a label, not an allocation.** Take the next free number at the
  time you write the file (`ls docs/phases | tail`). If another branch lands
  first and your number is taken, it is harmless: two files with the same `NN`
  and different slugs coexist, and history reads fine because the slug carries
  the meaning. Do **not** rebase to renumber, and do **not** edit another
  branch's file.
- **The PR cell and the index died with the file** — put the PR link in the
  entry's own front matter or body if it matters, never in a shared table.
- **The "Next" roadmap moved.** Open work is tracked where the work is: a
  `plan/` document for a designed multi-phase effort, an issue, or the PR
  description. Do not resurrect a central todo list in the repo.
- The entry is written once and not rewritten afterwards; a later change that
  corrects it is a new entry that says so, not an edit to history.
- Keep the entry to what is useful to continue the work — what was done, files
  changed, tests run with results. It does not need to restate the commit
  message at length.

## Rule: work in a worktree

Before making changes, create a worktree inside the project:

```
git worktree add wt/<feature-name> -b feat/<feature-name>
cd wt/<feature-name>
```

- Work in `wt/<feature-name>` — the branch `feat/<feature-name>` starts
  there and carries the work.
- Worktrees live in `wt/` and are ignored (see `.gitignore`).

**A worktree is per-task scratch space.** The goal is that `wt/` only ever
contains work that is still in flight — a worktree is created for one task and
gone once that task has landed.

- **One worktree per task, removed when it lands.** After its PR is merged
  (step 7 of "when you finish a functionality") it is removed with
  `git worktree remove wt/<feature-name>`. A worktree that outlives its merged
  branch is a bug, not spare capacity — they cost gigabytes each.
- **Never force.** `git worktree remove` refuses when there are modified or
  untracked files, and that refusal is the point: it means work would be lost.
  Do not pass `--force` to get past it. Inspect what is there, keep anything
  real, and only then remove.
- **Never `git branch -D`.** Use `-d`, which refuses an unmerged branch. An
  unmerged branch is kept, not deleted.
- **A merged worktree must be provably empty.** Before removing one, both must
  hold: `git -C wt/<name> status --porcelain` prints nothing, and
  `git log --oneline main..<branch>` prints nothing. Either one printing
  anything means keep it and report it.
- **Cleanup is a scheduled chore.** When several worktrees have accumulated,
  audit them all at once: list each with its branch, merge state, uncommitted
  state and size, remove the provably-merged ones, and report the space
  reclaimed. Never remove the worktree of a task in progress, and never remove
  one whose branch is not in `main`.

## Rule: when you finish a functionality

**Development stays local.** A feature lives on its branch in
`wt/<feature-name>` and nothing leaves the machine until the human has
validated it. Never open a PR in the middle of development — not as a draft,
not as a placeholder, not to "see if CI passes".

**Ownership.** Subagents author the code. The orchestrator runs the suite,
builds the binary, opens the PR and merges it — it verifies and releases
finished work, it does not implement. The human is the only one who validates.
The order below is fixed. There is no contradiction with "Rule: orchestrate,
never work in the main session": that rule bans doing the implementation, and
its own "Review, then verify" clause makes running the workspace suite the
orchestrator's job. Steps 1–3 here are that verification, run on finished work.

1. **Run the full suite — orchestrator.** `cargo test --workspace`, all green,
   nothing skipped or filtered (see "Running the tests" for `TMPDIR`). A red
   or partial run stops the sequence here.
2. **Write the record — orchestrator.** One file, before the human is asked to
   validate (so the record is never behind the branch):
   - `docs/phases/NN-slug.md` — the next free number at the time you write it
     (`ls docs/phases | tail`), zero-padded, and a kebab-case slug from the
     title (`51-the-rail-hides-inactive-environments-too.md`).
     Open with `# Phase NN — <title>`, then what was done, files changed, and the
     tests run with their results.
   - **Nothing else.** There is no index to append a row to (see "Rule: keep
     everything documented"). A duplicate `NN` from a branch that landed first
     is harmless — do not renumber, do not touch another branch's file.
3. **Build the release binary — orchestrator.** `cargo build --release -p
   rally` from the worktree; the binary is at
   `wt/<feature-name>/target/release/rally`. Do not set `CARGO_TARGET_DIR`.
4. **Human validates.** Hand over that exact path, plus what to try and what
   should happen, then wait. Nothing is committed, pushed, PR'd or merged
   while waiting — no merge before the human says it is good.
5. **Commit and push — after approval only.** Commit everything in the
   worktree, then `git push -u origin feat/<feature-name>`.
6. **Open the PR — orchestrator.** `gh pr create -R 0xSSfL/rally --title "..."
   --body "..."`, one PR per feature.
7. **Merge and clean up — orchestrator.** Merge the PR to `main` once it
   passes review/CI, confirm it landed, then
   `git worktree remove wt/<feature-name>`.

**Installed binary — always after merge.** The binary the human actually runs
is `~/.local/bin/rally` (the background service is started from there). Once a
PR has landed, pull `main`, run `cargo build --release -p rally` **from the main
checkout**, and copy `./target/release/rally` to `~/.local/bin/rally`. Do not
set `CARGO_TARGET_DIR`; do not leave a stale binary at that path. A worktree
build is only for validation, never the installed one.

**If the human finds a problem**, the work goes back to the owning subagent in
the same worktree — not a new branch, not a fresh session. The sequence
restarts at step 1, and no PR exists until it passes.

## Project overview

A coding agent in Rust: a CLI, a TUI, a local API/web server, and a
self-hosted relay for reaching your other machines. A Cargo workspace of 19
crates:

- `crates/rally` — the binary: CLI (`src/cli/`), commands
  (`src/commands/`), `run`/`serve`/TUI entry points, login picker.
- `crates/rally-tui` — the terminal interface (sessions, editor, panels).
- `crates/rally-voice` — voice dictation: microphone capture, energy VAD, and
  the warm local speech-to-text worker.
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
`OPENCODE_*` variables and the HTTP API. rally's own database is `rally.db`,
inside rally's own data directory. See `docs/USAGE.md`
for the commands and `docs/phases/` for the record of each change.
