# Phase 84 — Factory floor F3: child-session controls

Factory F3 adds controls to the Factory floor that act on the selected task's child sessions.
Branch `feat/factory-f3`, worktree `wt/factory-f3`, from `main` at `2c4c1cc`. Nothing was committed,
pushed or PR'd; this is the local validation record.

## Tool seam used (no new seam needed)

`send_message` and `interrupt_agent` are `rally-tools` tools whose authority is the `ToolHost`
methods `session_prompt(id, text, Some(true))` and `session_interrupt(id)`. On the connected server
those host methods resolve to exactly the same operations the TUI's HTTP client already reaches:

- `CoreHost::session_prompt` → `Sessions::prompt` + `wake(Scope::Input)`; TUI `Client::prompt` →
  `POST /api/session/{id}/prompt` → `Sessions::prompt` + `wake(Scope::Input)` (with `resume != false`).
- `CoreHost::session_interrupt` → `coordinator.interrupt`; TUI `Client::interrupt(id, false)` →
  `POST /api/session/{id}/interrupt?resume=false` → `coordinator.interrupt`, no inbox promotion.

Both are invoked with `App::call` from `factory.rs`/`input.rs`, so the floor acts through the same
server operations as the Phase C tools without importing `rally-tools` into `rally-tui` or editing
any unowned crate. Stopping here was not needed: the seam exists.

## What was built

- **Four controls on an expanded task row.** `o` focuses the selected child's session locally via
  `App::navigate(Route::Session(id))` (no tool call), `w` jumps to the task worktree with the existing
  `App::set_home_location`, `m` opens a user-typed message prompt, `x` opens an interrupt
  confirmation. `←`/`h` and `→`/`l` move the child selection in the agent list.
- **Message send.** `m` opens a `Body::Prompt` with an empty value; only text the person types is
  submitted. On submit, `input.rs` sends `json!({id, text, delivery: "steer"})` through
  `Client::prompt` (the `send_message` resume path). Empty text or an empty target does nothing.
- **Interrupt confirmation.** `x` opens a `Body::Confirm` defaulting to Cancel; confirming calls
  `Client::interrupt(id, false)` (the `interrupt_agent` host path). The message says the child's
  inbox is left alone.
- **Remote rows are read-only.** `Factory::action_disabled(action, on_this_machine)` returns
  `Disabled::Remote` before any navigation or request for every action when the connected server is
  not this machine (`opts.local_server && fleet.env.is_none()` is false). A refused key produces an
  info toast that says the row is read-only. The unit test asserts all four actions and all four
  keys are refused on a remote row.
- **F2 keys preserved.** `↑↓`, `enter`, `tab`, `r` and `esc` keep their behaviour; a regression test
  drives them with the new controls installed.

The F3 key hints and control-state visuals are **not** in this change: `crates/rally-tui/src/ui/
factory_view.rs` belongs to the concurrent F4-view worktree. `Action::{label,key}` and `Disabled`
are public data in `factory.rs` so that agent can render hints and the disabled reason without
duplicating control logic. The `r` branch was deliberately left as `self.load_factory()` — the
F4-view agent's `refresh_remote_factory` lives on `Fleet` in `wt/factory-f4-view` and is not present
in this worktree's `App`, so the requested one-line `self.refresh_remote_factory()` edit would not
compile here. That integration belongs to the owner of `view.rs`/`fleet.rs`.

## Files changed

- `crates/rally-tui/src/app/factory.rs` — F3 action/disabled model, target-child helper, action
  dispatch, two dialog openers and the five new key arms.
- `crates/rally-tui/src/app/factory_tests.rs` — six F3 tests: each action key reaches its action,
  send/interrupt open the right dialog, all actions disabled on a remote row, and F2 keys still work.
- `crates/rally-tui/src/app/input.rs` — two dialog-purpose branches: prompt submit → `Client::prompt`
  and interrupt confirm → `Client::interrupt`.
- `docs/phases/84-factory-floor-f3.md` — this record.

## Tests

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui --no-fail-fast factory_tests` — 29 tests:
28 passed, 1 failed on the first run because the shared test harness defaults `local_server=false`
(the F3 fixture now sets `local_server=true` explicitly). Rerun after the fixture fix:

```
test result: ok. 29 passed; 0 failed; 0 ignored; 0 measured; 795 filtered out; finished in 8.90s
```

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui --no-fail-fast` — full suite:

```
test result: ok. 819 passed; 0 failed; 5 ignored; 0 measured; 0 filtered out; finished in 263.78s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s  (doc-tests)
```

`TMPDIR=/var/tmp/rally-tmp cargo check -p rally --tests` — EXIT=0, only pre-existing warnings.

## TUI proof

Debug binary built with `TMPDIR=/var/tmp/rally-tmp cargo build -p rally` (EXIT=0). Separate tmux
server `-L f3probe` (prefix `C-b`, so `ctrl+space` is not swallowed), scratch directory
`/var/tmp/rally-f3-probe` outside `$HOME` with isolated `HOME`/`XDG_*`, launched `--standalone`
from the seeded worktree directory. Seed: kv rows `subagent-task:ses_f3root:f3alpha` and one live
claim, plus a root-level child session `ses_f3child` (agent `build`, `agentName=builder`) and a
`.rally/team.md`. Launching from inside the worktree was required for the store to load that child:
the startup session list is scoped to the launch directory.

Floor after `C-Space`, `F`, `Enter`:

```
FACTORY FLOOR   ctrl+space shift+F · ↑↓ select · enter details · tab panels · r refresh · esc back
▸ f3alpha  —  [0 running · 1 idle]  local
    branch feat/f3alpha · /var/tmp/rally-f3-probe/proj/wt/f3alpha · diff — · claims /var/tmp/rally-f3-pro…
    [Detail]  · Timeline   (tab to switch)
    Team plan  (.rally/team.md, read-only)
      # Team plan
       Lead: orchestrator
       F3 live proof.
    Agents
      builder · ses_f3child · build · — · idle
        step — · tool — · last —
    Claims
      /var/tmp/rally-f3-probe/proj/wt/f3alpha… — builder (ses_f3child)
```

After `m` and typing `F3 live message`:

```
                                                                         Send message to child                              esc

                                                                         F3 live message

                                                                         submit enter
```

After `Escape`, `x`:

```
                                                                         Interrupt child?                                   esc

                                                                         Stop builder's current turn? Its inbox is left alone.

                                                                                                               Cancel  Confirm
```

`Tab` switched to `Detail  · [Timeline]` and `Down` kept the selection on `f3alpha`. The live
remote-row state was not reachable: the scratch fleet has no machines, so `fleet.focus` offered
nothing to switch to. `every_action_is_disabled_when_the_row_is_remote` in `factory_tests.rs` is
authoritative for that state, and the rendered hint/disabled reason belongs to the F4-view agent.

Cleanup: `tmux -L f3probe kill-server`, scratch directory removed, no real database or config
touched.

## Deviations

- The F3 key hints are in `Action::key()`/`Action::label()` as data, not rendered in
  `factory_view.rs` (owned by another agent this round).
- The `r` seam could not be applied inside this worktree: `App::refresh_remote_factory` arrived
  with the parallel F4-view branch, so adding the call here alone would not compile. After both
  branches were rebased together, the orchestrator applied it in the combined tree: the `r` arm
  now calls both `self.load_factory()` and `self.refresh_remote_factory()`.

## Workspace suite (combined F3 + F4-view tree)

`TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast` ran all 227 binaries; 3850 tests
passed and two timing-sensitive tests failed under load:

```
run_stopped_by_a_signal_cancels_and_exits_at_once: ["run","--standalone","BG_SHELL","now"] took 2.21s
app::perf::perf_frame_cost_independent_of_transcript_length: 1500 msgs took 49.32 ms (budget 40 ms)
```

Both passed when rerun alone in the same tree:

```
rally --test e2e run_stopped_by_a_signal...  ok. 1 passed; finished in 47.51s
rally-tui --lib app::perf::perf_frame_cost... ok. 1 passed; finished in 16.82s
```

Neither test touches the files in this change.
