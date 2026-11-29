# Phase 77 — Factory floor F1: read-only floor, local first

Phase F1 of `plan/factory-floor.md`. Implemented on `feat/factory-floor-f1`
(worktree `wt/factory-floor-f1`). Nothing was committed, pushed or PR'd.

## What was done

- Added `Route::Factory` beside `Home`/`Session`/`Plugin`, an `App::factory`
  (`factory::Factory`) field, and a `factory` app module with a `Snapshot` /
  `Task` / `Agent` / `Claim` model plus a pure `map_tasks` → `rows` mapping.
- Rendered the floor through `ui::factory_view`: a header, one two-line row per
  active task, and an expanded detail block with agent cards and live claims.
  The tab rail is untouched. Empty state says there are no active tasks and
  shows the open chord.
- Added `<leader>shift+f` to open the floor, ↑↓/`j`/`k` to select, `enter` to
  expand, `esc` to return to the previous route. The floor's own keys are
  handled before the prompt's, and printable keys are swallowed so they never
  land in a prompt hidden behind the floor.
- Rows were originally derived from child sessions whose `location.directory`
  differs from their parent's (the Phase D task-worktree shape). Branch,
  objective, diffstat and claims were rendered as `—` because the TUI store had
  no read path for the Phase D kv rows. **This was superseded in the second
  round below, which wires the landed snapshot endpoint.**
- Every rendered string passes through a redactor for credential-shaped keys
  (`authToken`, API/private keys, turn-offer material, password).
- Added `app/factory_tests.rs` with six tests: leader-open/Esc-return,
  selection movement + Enter expansion, empty floor, expired-claim filtering,
  grouping/failure attention, and claim conflicts (now 15 tests after the
  second round).

## Leader-key choice and conflict check

`<leader>shift+f` (shown as `ctrl+space shift+F` with the shipped leader).

Checked against `crates/rally-tui/src/keymap/defs.rs`:
- Leader+`f` and leader+`shift+f` are **not** in the table. `f`-family bindings
  are unmodified `f2`/`shift+f2` (`model.cycle_recent*`) and the `ctrl+f` /
  `alt+f` / `alt+shift+f` editor/diff bindings — none are leader sequences.
- The fleet rail is `<leader>e` / `<leader>shift+e`; the terminal is
  `<leader>t` / `<leader>shift+t`. `shift+f` does not collide with either.
- `prefix_tests::no_two_leader_bindings_collide` therefore stays valid: no
  entry was added to `defs.rs` (that file is outside F1's ownership). The chord
  is matched directly in `on_key`, and the view obtains the leader text from
  `Keybinds::leader_text`, so a user override is honoured.

`enter`, `escape`, `up`/`down` and `j`/`k` are handled by the floor before the
prompt when `Route::Factory` is active; `ctrl+*` global commands keep their
normal bindings.

## Data seam (recorded in round one)

Phase D stores task records at `subagent-task:<root>:<task>` and claims at
`subagent-claim:<root>:<path>` in rally's own kv store. At round one there was
**no HTTP read endpoint** for kv rows (`crates/rally-server/src/rally_api.rs`
exposed only `/api/rally/import`, `/api/rally/import/sources` and
`/api/rally/usage/records`; `/api/worktree` returned just directory/strategy).
F1 degraded rather than widening file ownership, so the first version showed
`—` for objective, branch, diffstat and claims. A follow-up owning `api/`,
`rally-server` and `rally-backend` landed `GET /api/rally/factory/snapshot` as
PR #57, commit `30eac6e`; the second round below wires it in. No new event type,
transport or storage access was introduced by F1.

## Files changed

- `crates/rally-tui/src/app/mod.rs` — module, `Route` variant, `App` field/init, test module.
- `crates/rally-tui/src/app/factory.rs` (new) — snapshot model, mapping, input keys.
- `crates/rally-tui/src/app/factory_tests.rs` (new) — tests.
- `crates/rally-tui/src/app/input.rs` — leader chord interception and floor key layer.
- `crates/rally-tui/src/app/view.rs` — `Route::Factory` render arm.
- `crates/rally-tui/src/ui/factory_view.rs` (new) — body lines and buffer drawing.
- `crates/rally-tui/src/ui/mod.rs` — module registration.
- this record.

## Tests (round one, verbatim results captured)

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui` (full run, under heavy
concurrent load from other branches' suites):

```
test result: FAILED. 773 passed; 3 failed; 5 ignored; 0 measured; 0 filtered out; finished in 707.80s

failures:
    app::factory_tests::an_empty_floor_shows_the_leader_hint_and_never_crashes
    app::factory_tests::down_and_up_move_the_selection_and_enter_expands_the_row
    app::perf::perf_frame_cost_independent_of_transcript_length
```

The two factory failures were caused by the tests' assertions, not view code:
- `down_and_up_move_the_selection_and_enter_expands_the_row` asserted a clamp
  of 2 where the actual value was 3 (the test created three tasks).
- `an_empty_floor_shows_the_leader_hint_and_never_crashes` asserted `shift+F`
  in a header that had been truncated to fit 100 columns.

Both assertions were corrected (floor selection is clamped by the actual task
count, and the header drops a decorative separator so the hint fits) and
`App::open_factory` no longer calls `refresh_factory` (which re-clamped the
cursor against a stale empty snapshot). The `perf` failure is a recorded
load-sensitive flake (53.44 ms with 1500 messages against a 40 ms budget) in
`app/perf.rs`, unrelated to this change.

**That full suite was not rerun immediately after those fixes**, at the first
round's explicit instruction to stop competing with the main workspace suite.
`TMPDIR=/var/tmp/rally-tmp cargo check -p rally-tui --tests` at that point:
`EXIT=0` — no errors; only pre-existing warnings (`unused_mut` in
`app/selection.rs` and `app/fleet_tests.rs`, plus three unused
workspace-dependency warnings). The second round below reran the suite in full.

## Tmux proof (round one)

**Status at round one: not performed.** The orchestrator asked to stop the
running suite and report with the results already captured; the release binary
and a scratch PTY check were not run. The tmux proof was performed in the
second round below.

---

# Second round — wire F1 to the landed factory snapshot endpoint

This section records the state of the branch after rebasing onto `30eac6e`
(`feat(api): read-only factory snapshot endpoint (#57)`), which landed the
endpoint F1 previously reported as missing. Nothing was committed, pushed or
PR'd.

`git fetch origin && git rebase origin/main` succeeded cleanly (the work was
stashed around the rebase and restored after it). `git log --oneline -3` on the
branch starts at `30eac6e`, confirming the branch sits on top of it. No
conflict occurred.

## What changed in round two

- `app/factory.rs`: replaced the session-derived task guessing with the real
  server snapshot. `App::load_factory()` calls `client.factory_snapshot()` via
  `App::spawn` (no blocking call on the UI thread) and `factory_loaded` maps
  `FactorySnapshot` → the floor's `Snapshot`.
  - One `Task` per `FactoryTask`, keyed by `directory`; `slug` and `branch` now
    come from the task record and are no longer `—`.
  - `FactoryClaim`s attach to a task when the claim's `root` matches the task's
    `root` **and** its path is inside the task directory. `path_inside` is
    separator-aware: `/w/task` matches `/w/task/a.rs` but not
    `/w/task-2/a.rs`. Claims from another root never attach.
  - Agents still come from the TUI's own session store, grouped by the worktree
    directory a child session runs in. No agent is fabricated; a worktree with
    no child session renders `—` under Agents when expanded.
  - `objective` and `diffstat` remain `—` (F2). `machine` stays `local`.
- Loading and failures: `Factory` gained `loading` and `notice: Option<Notice>`.
  Opening the floor or pressing unmodified `r` starts a reload; the body shows
  `Reading the floor…` while it is in flight.
  - `ApiError` is publicly inspectable from the app layer (as `app/import.rs`
    already demonstrates), so `too_old()` downcasts it and treats status
    `404`/`501` as `Notice::TooOld`: an empty floor with the visible notice
    "This machine's rally is too old to report the factory floor. Upgrade
    rally there." — not an error, not a crash.
  - Any other failure is `Notice::Failed(message)`: an empty floor with the
    message and "Press r to try again." No new transport or endpoint was added.
- `ui/factory_view.rs`: renders the loading line, the two notice variants, and
  the `r refresh` hint. Every string still passes through the credential
  redactor (`authToken`, API/private keys, turn-offer material, password).
- `app/factory_tests.rs`: kept the pure-mapping tests (now against `map_wire`)
  and added coverage for real slug/branch from a snapshot, a claim outside the
  task directory, the `/w/task` vs `/w/task-2` sibling-prefix case, a claim from
  another root, the `404`/`501` too-old notice, a retryable 500 notice, `r`
  starting a reload, the loading state, and rendered-secret redaction. All use
  the existing `app()`/`render()` harness and `install()`; no network calls.

## Proof (second round)

`ps -eo args | grep '[c]argo'` was checked before the run; a main-session
release build was found and waited out so the suite ran alone.

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui` — verbatim totals:

```
test result: ok. 785 passed; 0 failed; 5 ignored; 0 measured; 0 filtered out; finished in 216.21s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

`TMPDIR=/var/tmp/rally-tmp cargo check -p rally --tests` — `EXIT=0` (only
pre-existing warnings).

`TMPDIR=/var/tmp/rally-tmp cargo build -p rally` in the worktree — `EXIT=0`,
no `CARGO_TARGET_DIR` set; binary at `wt/factory-floor-f1/target/debug/rally`.

### Tmux proof (performed)

Separate tmux server with a non-conflicting prefix (`-L rallyprobe`) so
`ctrl+space` was not swallowed; scratch dir `/var/tmp/rally-factory-probe`
outside `$HOME`, with isolated `HOME`/`XDG_CONFIG_HOME`/`XDG_DATA_HOME`, and
`--standalone`:

```
tmux -L rallyprobe new-session -d -s rally -x 200 -y 50 "cd /var/tmp/rally-factory-probe && HOME=... XDG_CONFIG_HOME=... XDG_DATA_HOME=... /home/souaib/Work/rally/wt/factory-floor-f1/target/debug/rally --standalone"
tmux -L rallyprobe send-keys -t rally C-Space
tmux -L rallyprobe send-keys -t rally F
```

After the chord (capture, first 30 lines):

```
FACTORY FLOOR   ctrl+space shift+F · ↑↓ select · enter details · r refresh · esc back

No active tasks in this environment.
Rows appear when a child session runs in its own worktree.
```

After `Down` (same screen — there are no rows to select in this empty scratch
environment, and the floor stays stable; selection movement with rows present
is covered by the unit tests):

```
FACTORY FLOOR   ctrl+space shift+F · ↑↓ select · enter details · r refresh · esc back

No active tasks in this environment.
Rows appear when a child session runs in its own worktree.
```

Cleanup: `tmux -L rallyprobe kill-session -t rally`. The scratch DB
`/var/tmp/rally-factory-probe/.local/share/rally/rally.db` has
`SELECT count(*) FROM session_v2` = `0` and `SELECT count(*) FROM worktree` =
`0`, so no session/worktree was created and nothing needed deleting.

## Deviation

The tmux probe could only assert the open chord and the empty-floor notice: the
scratch environment has no task worktrees, so there was no selected row to move
between and no live server snapshot to render. Real branch/claims rendering is
covered by the unit tests against the landed wire types. Everything else in the
brief is implemented as specified.

## Orchestrator's live tmux proof with seeded data

The subagent's tmux probe used an empty scratch database, so it could only show
the empty state. The orchestrator repeated it with two real Phase D kv records
seeded into the scratch database of the F1 debug binary's own server, then drove
the floor through a separate tmux server (`-L f1probe`, prefix `C-b`) in
`/var/tmp/rally-f1-probe` outside `$HOME`:

Before (welcome screen, no floor): `Ask anything… "What is the tech stack of this project?"`.

After `C-Space`, `F`:

```
FACTORY FLOOR   ctrl+space shift+F · ↑↓ select · enter details · r refresh · esc back
▸ alpha  —  [0 running · 0 idle]  local
    branch feat/alpha · /w/proj/wt/alpha · diff — · claims /w/proj/wt/alpha/src/…
  beta  —  [0 running · 0 idle]  local
    branch feat/beta · /w/proj/wt/beta · diff — · claims —
```

After `Down`:

```
FACTORY FLOOR   ctrl+space shift+F · ↑↓ select · enter details · r refresh · esc back
  alpha  —  [0 running · 0 idle]  local
    branch feat/alpha · /w/proj/wt/alpha · diff — · claims /w/proj/wt/alpha/src/…
▸ beta  —  [0 running · 0 idle]  local
    branch feat/beta · /w/proj/wt/beta · diff — · claims —
```

This asserts on the rendered screen: real slugs and branches came from the
server snapshot, the live claim is shown on `alpha` and `—` on `beta`, and the
`▸` selection moved from `alpha` to `beta`. Cleanup: `tmux -L f1probe
kill-server`, scratch directory removed.
