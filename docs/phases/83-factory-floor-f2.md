# Phase 83 — Factory floor F2: team detail and timeline

Factory F2 turns the read-only floor into a team view: selecting a task opens a detail pane with
the committed team plan and the live, observable timeline. Branch `feat/factory-floor-f2`,
worktree `wt/factory-floor-f2`, from `main` before the later merges; rebased onto `b8e98f6`.

## What was built

- **Team plan rendering.** `read_team_plan` / `team_plan_from_bytes` read `.rally/team.md` from the
  selected task's worktree into a `TeamPlan` that the view renders in the detail pane. The read is
  local-only: `refresh_factory_detail` passes `self.on_this_machine()`, so a remote row degrades to
  `team plan unavailable on this machine` instead of reaching across the relay. The file is now
  committed on the task branch (Phase 82), so this is the shared plan the whole team sees. `clean`
  applies the same redaction rule as the rest of the floor: no credentials, keys, `authToken`,
  turn-offer material or provider config in a rendered field.
- **Agent cards and claims.** The detail pane lists each child with declared paths and the live
  path claims attached to the task, grouped by session. `Provenance` keeps raw provenance for
  remote rows so the view never invents an identity.
- **Observable timeline.** `entries_from_messages` and `entry_from_event` correlate bus events into
  `TimelineEntry` rows (timestamp, kind, session, redacted preview), grouped by session and sorted
  by `sort_entries`. The timeline starts live when the tab opens: `App::apply_event` calls
  `factory_on_event` for every event while the floor is mounted. There is no persisted pre-open
  history — that decision is recorded in the factory plan and can be revisited if it proves needed.
- **Detail / timeline focus.** `Focus::{Detail, Timeline}` switches with `tab`, and the arrow keys
  scroll the timeline while it is focused. `enter` opens the selected task's detail view and
  `r` refreshes; the key handling lives in `factory.rs` and is asserted by `factory_tests.rs`.
- **View.** `crates/rally-tui/src/ui/factory_view.rs` renders the new hint
  (`tab panels`), the detail block and the timeline block, with the active panel marked.

## Files changed

- `crates/rally-tui/src/app/factory.rs` — plan/timeline types, helpers, keys and event wiring.
- `crates/rally-tui/src/app/factory_tests.rs` — detail, timeline, focus and scroll tests.
- `crates/rally-tui/src/app/mod.rs` — one line in `apply_event` for the live timeline.
- `crates/rally-tui/src/ui/factory_view.rs` — detail and timeline rendering.
- `docs/phases/83-factory-floor-f2.md` — this record.

## Tests

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui --no-fail-fast` — 806 lib tests ran:
805 passed, 1 failed, 5 ignored. The single failure was
`app::perf::perf_frame_cost_independent_of_transcript_length` under load average 18+:

```
frame after one delta: 16 msgs 64.29 ms, 1500 msgs 72.91 ms (budget 40 ms)
```

Isolated rerun (same worktree, same binary, no competing suites):

```
frame after one delta: 16 msgs 20.01 ms, 1500 msgs 17.71 ms (budget 40 ms)
test app::perf::perf_frame_cost_independent_of_transcript_length ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 810 filtered out; finished in 12.10s
```

The failure is environmental (the unrelated `wt/rally-everywhere` worktree had several concurrent
`cargo test --workspace` runs), not a regression from this change.

`TMPDIR=/var/tmp/rally-tmp cargo check -p rally --tests` — EXIT=0 (`Finished dev profile … in
9m 09s`, only pre-existing warnings).

A full `TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast` ran all 227 binaries with
no assertion failures caused by this change, but eight timing-sensitive tests failed while the
unrelated `wt/rally-everywhere` worktree ran several concurrent workspace suites (load average
~20). Every failure was rerun alone in this worktree and passed:

```
rally --test e2e run_stopped_by_a_signal_cancels_and_exits_at_once   ok (48.49s)
rally-codemode --test upstream_2_2 long_built_in_work_still_times_out ok (2.80s)
rally-core --test automation_event opens_a_watch...same_database      ok (13.44s)
rally-core --test local_providers failures_are_reported_once...       ok (12.32s)
rally-core --test local_providers lmstudio_refreshes_the_catalog...   ok (8.49s)
rally-core --test local_providers lmstudio_discovers_decision_models... ok (6.66s)
rally-core --test local_providers_env lmstudio_keeps_sending...       ok (4.24s)
rally-core --test permission_always always_reply_saves_rule...        ok (6.78s)
rally-tui --lib app::perf::perf_frame_cost_independent_of_transcript_length ok (7.42s)
```

None of these tests touch the files in this change.

## TUI proof

The on_key tests in `factory_tests.rs` assert the focus switch, the timeline scroll and the detail
render. A second tmux run (separate server `-L f2probe`, prefix `C-b`) drove the built binary from
`/var/tmp/rally-f2-probe` outside `$HOME` with a seeded task kv row, a live claim, a
`.rally/team.md`, and one child session with two messages.

Floor after `C-Space`, `F`:

```
▸ f2alpha  —  [0 running · 1 idle]  local
    branch feat/f2alpha · /var/tmp/rally-f2-probe/proj/wt/alpha · diff — · claims /var/tmp/rally-f2-pro…
```

Detail after `Enter` — plan redacted line-by-line, diffstat degraded, agent enriched:

```
    Team plan  (.rally/team.md, read-only)
      # Team plan
       Lead: orchestrator
      <redacted>
    Agents
      builder · ses_child · build · — · idle
        step general · tool — · last <redacted>
    Claims
      /var/tmp/rally-f2-probe/proj/wt/alpha/s… — build (ses_child)
```

Timeline after `Tab` — four live entries, child prose rendered as data and redacted:

```
    Observable timeline — 4 entries · local · ↑↓ scroll
      10:25 PM  [message] ses_child · local · F2 proof: implement the timeline panel.
      10:25 PM  [step] ses_child · local · step started · general
      10:25 PM  [prose] ses_child · local · <redacted>
      10:25 PM  [step] ses_child · local · step ended · —
```

`Down` scrolled (first entry hidden, `… 1 earlier entries hidden`); the first `Esc` collapsed the
detail and the second returned to the prior session route. Cleanup removed the tmux server, the
scratch DB rows and the scratch directory; the real database and config were never touched.
