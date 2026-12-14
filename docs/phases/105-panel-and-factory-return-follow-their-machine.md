# Phase 105 — Panel and factory return follow their machine

Follow-ups 1 and 2 from `docs/phases/104-one-fleet-wide-tab-list.md`.
Branch `feat/tab-followups`, cut from `cd02d1e`.

## What was done

1. **A panel or diff does not follow focus.** `focus_host` is the one place
   that swaps `client`/`store`/`host_dirs` to another machine. After its
   same-host branch (which only re-points an endpoint and must close nothing),
   it now calls the existing `close_panel()` and resets `panel_requested` to
   `Presentation::Panel`. A panel and its diff belong to the session they were
   opened on, and a session lives on exactly one machine, so nothing valid
   remains once focus moves. `terminal_open` and the terminal are untouched.
2. **`previous_route` is per host.** The single `Option<Route>` is now
   `HashMap<HostKey, Route>`. `open_factory` records the current host's route;
   `close_factory` removes **that** host's entry and navigates to it (Home when
   absent), leaving other machines' entries alone. `navigate` still focuses a
   route's host, so a return lands on the machine the floor was opened from
   only when that machine is the one closing it.

## Files changed

- `crates/rally-tui/src/app/mod.rs` — `focus_host` closes the panel on a real
  host change and resets its presentation; `previous_route` is host-keyed.
- `crates/rally-tui/src/app/factory.rs` — per-host record and consume.
- `crates/rally-tui/src/app/factory_tests.rs` — the prior-route test reads the
  current host's entry.
- `crates/rally-tui/src/app/host_tests.rs` — two new tests:
  `a_panel_does_not_follow_focus_to_another_machine` and
  `closing_the_factory_returns_on_the_machine_it_closes_on`.

## Tests

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui -- --test-threads=1`

- Full run: **905 passed, 1 failed, 5 ignored**. The failure is
  `app::perf::perf_frame_cost_independent_of_transcript_length`, the known
  render-budget timing flake: `1500 msgs 40.41 ms (budget 40 ms)`, i.e. 0.41 ms
  over, while the machine was at load ~20 on 8 cores from other worktrees'
  builds. It passes 3/3 when run alone on this branch, and `perf.rs` is not
  touched by this branch.
- A second full run was stopped by the harness at one hour under the same
  load, with 578 tests passed and no failures at that point.
- Both new tests pass individually (and in the 33-test `host_tests` group).

## Revert checks

- Item 1, with the `close_panel()` call removed:
  `a_panel_does_not_follow_focus_to_another_machine` fails with
  `the panel was A's session's, not B's`; restored, it passes.
- Item 2, with `close_factory` draining any host's entry (the old global
  slot): `closing_the_factory_returns_on_the_machine_it_closes_on` fails with
  `B had nothing open before the floor, so it lands on Home`
  (`left: Session(this machine, "ses_work")`, `right: Home`); restored, it
  passes.
