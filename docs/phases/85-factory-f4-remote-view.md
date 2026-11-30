# Phase 85 — Factory floor F4: remote view

F4's view half: render the Connect machines from the landed `RemoteFactorySnapshot` on the Factory
floor. Branch `feat/factory-f4-view`, worktree `wt/factory-f4-view`, from `main` = `2c4c1cc`.
Rendering, storage of the last snapshot and the spawn/refresh helper are in the owned files; the two
live call-site seams are **not applied here** (their files are owned by another agent this round) and
are given verbatim below. Nothing was committed, pushed or PR'd.

## What was built

- **`lines_with_remote(factory, remote, now, leader, width, t)`** in
  `crates/rally-tui/src/ui/factory_view.rs` renders a landed snapshot on the same floor as the local
  rows. `lines()` now delegates to it with `remote = None`, so every existing caller keeps the
  F1/F2 body. For each non-local machine it draws a header with the device name, its `[online]` /
  `[offline]` state and `status.label()`, then that machine's task rows. The device name is the
  provenance on each remote row, and every remote line is visibly marked `read-only`. A machine
  that answered with an empty floor gets an `no active tasks` line, never an error. Problems come
  from `snapshot.problems()`; a machine whose status is not `Ok` gets its `status.message()`
  rendered on its own `! …` line, so `offline`, `too old — upgrade rally there` and a redacted
  failure reason are distinguishable from an empty floor. Claims are flattened with
  `snapshot.claims()`, keeping their device-name provenance in the existing field — no parallel
  provenance and no new wire type.
- **`draw_with_remote(buf, area, t, factory, remote, now, leader)`** is the matching draw entry.
  `draw()` delegates to it with `remote = None`. No action, click target, key or route is added:
  remote rows are read only, and control still needs the existing `fleet.trusted_devices` grant
  plus an opt-in that does not exist yet. No field outside the landed types is rendered and no
  secrets are handled here — the data path redacts, and every string still passes through the
  floor's `clean` / `short` redactor before it reaches a buffer.
- **`Fleet::remote_factory: Option<RemoteFactorySnapshot>`** in `crates/rally-tui/src/app/fleet.rs`
  holds the last gathered snapshot. It starts `None`; per-machine failures are statuses inside it,
  never an error that blanks the floor.
- **`App::refresh_remote_factory()`** in the same file spawns `gather_remote_factory()` with the
  same `App::spawn` pattern `factory.rs` uses for its local read. It stores the snapshot on success
  and marks the app dirty; a whole-gather failure (no `switch_env` hook) is a toast and leaves the
  previous snapshot in place. It resolves machines through `SwitchHook::resolve` and never moves
  `App::client` or records an environment switch. This is the helper the `r` seam calls.

The two call sites that make this live are **not in this worktree's owned files** and were left
untouched, per the round's ownership split. The exact replacements are below.

## Files changed

- `crates/rally-tui/src/ui/factory_view.rs` — `lines_with_remote`, `draw_with_remote`, remote machine
  / task / claim / problem rendering; `lines` and `draw` now delegate with `remote = None`.
- `crates/rally-tui/src/app/fleet.rs` — `Fleet::remote_factory` field and `App::refresh_remote_factory`.
- `crates/rally-tui/src/app/fleet_tests.rs` — five new view-rendering tests, helpers to build a
  fixture snapshot and render floor lines without an `App` or a network.
- `docs/phases/85-factory-f4-remote-view.md` — this record.

No key, route, server, backend, transport or data-path file was changed.

## Tests

Five new tests in `app::fleet_tests`, all passing:

- `remote_rows_render_the_device_name_as_provenance`
- `an_offline_machine_shows_why_it_is_not_empty`
- `a_too_old_machine_renders_the_upgrade_hint`
- `local_rows_still_render_as_local`
- `a_redacted_marker_never_leaks_its_original_text_into_the_floor`

Verbatim focused run (five tests, filtered out the rest):

```
running 5 tests
test app::fleet_tests::an_offline_machine_shows_why_it_is_not_empty ... ok
test app::fleet_tests::remote_rows_render_the_device_name_as_provenance ... ok
test app::fleet_tests::a_redacted_marker_never_leaks_its_original_text_into_the_floor ... ok
test app::fleet_tests::a_too_old_machine_renders_the_upgrade_hint ... ok
test app::fleet_tests::local_rows_still_render_as_local ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 818 filtered out; finished in 0.00s
```

`ps -eo args | grep '[c]argo'` was checked before each proof run; no competing build was running.

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui --no-fail-fast` — verbatim totals from the final
run on the finished code:

```
test app::perf::perf_frame_cost_independent_of_transcript_length ... ok
test result: ok. 818 passed; 0 failed; 5 ignored; 0 measured; 0 filtered out; finished in 360.55s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```

An earlier run of the same suite was also green (818 passed, 0 failed, 5 ignored, 265.15s). The
only change between them was reverting an unnecessary local-row truncation edit back to the F1/F2
line, after which all five new view tests and the full suite were rerun.

`app::perf::perf_frame_cost_independent_of_transcript_length` passed in both runs (no isolation
rerun was needed):

```
test app::perf::perf_frame_cost_independent_of_transcript_length ... ok
```

`TMPDIR=/var/tmp/rally-tmp cargo check -p rally --tests` — `EXIT=0` on the final code (only
pre-existing warnings: unused `ratatui::style::Modifier` in `copy_mode.rs`, an unreachable call in
`rally-backend`).

No tmux proof: this change adds no keys, routes, panes or terminal handling — only rendering and its
unit tests. The two seams below are call-site substitutions, not new bindings.

## Exact seams for the main session

Both files are outside this phase's ownership and were intentionally **not edited**. Apply these
two replacements verbatim after both agents land.

### 1. `crates/rally-tui/src/app/view.rs` — pass the snapshot to the draw

Current line 72 (inside `Route::Factory => { ... }`):

```rust
                crate::ui::factory_view::draw(buf, main, &t, &self.factory, self.now(), &self.keybinds.leader_text);
```

Replace with:

```rust
                crate::ui::factory_view::draw_with_remote(buf, main, &t, &self.factory, self.fleet.remote_factory.as_ref(), self.now(), &self.keybinds.leader_text);
```

### 2. `crates/rally-tui/src/app/factory.rs` — re-gather remote machines on `r`

Current line 455 (inside `factory_key`):

```rust
            "r" => self.load_factory(),
```

Replace with:

```rust
            "r" => { self.load_factory(); self.refresh_remote_factory(); },
```

## Notes / deviations

- The brief said to stop and report a seam if the refresh needed an unowned file. It does: `r` is
  handled in `factory.rs`, and the live draw call is in `app/view.rs`. Both seams were applied by
  the orchestrator after the parallel F3 branch (which owns `factory.rs`) was rebased together with
  this one: `view.rs` now calls `draw_with_remote(... self.fleet.remote_factory.as_ref() ...)`, and
  the `r` arm calls `self.load_factory()` followed by `self.refresh_remote_factory()`. The floor
  now renders remote rows live.
- `RemoteFactoryRow` and `RemoteFactoryStatus` are used as landed; no data-type or redaction change
  was needed in `fleet.rs`. The only additions there are the stored snapshot and the spawn helper.

## Workspace suite (combined F3 + F4-view tree)

`TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast` ran all 227 binaries; 3850 tests
passed and two timing-sensitive tests failed under load and passed in isolation:

```
run_stopped_by_a_signal_cancels_and_exits_at_once  failed in suite (2.21s) → ok alone (47.51s)
app::perf::perf_frame_cost_independent_of_transcript_length  failed in suite (49.32/40 ms) → ok alone (16.82s)
```

Neither test touches the files in this change.
