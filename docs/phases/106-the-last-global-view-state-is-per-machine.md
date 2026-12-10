# Phase 106 — The last global view state is per machine

Follow-ups 3 and 4 from the M7 record (`docs/phases/104-one-fleet-wide-tab-list.md`),
plus a correction to phase 105. Branch `feat/tab-followups`, base `cd02d1e`.

## What was done

**Correction to phase 105.** `focus_host` closed the panel unconditionally on a host
change, and `close_panel` also clears `right_focus` — which a focused *terminal*
shares. The close is now guarded on `self.panel.is_some()`, and `panel_requested` is
reset only inside that guard. A test covers both halves: no panel → a focused
terminal keeps `right_focus` across a focus change; panel open → it closes and
`right_focus` goes false.

**Item 3: program status covers every machine's tabs.**
`tab_status_on(&Host, root)` runs the same body as `tab_status` (`tab_status_in`)
against an explicit machine's store; a tab on a non-focused host is never "the
current session" (the route's host is always the focused one). It returns `None`
when that host has no store yet, so a storeless machine contributes nothing instead
of being read from the wrong store. `program_status_sessions` now iterates all tabs
(plus the viewed session) and takes each title from its own host's store.

**Item 4a: transcript cache identity.** `TranscriptCache` gained `host: HostKey`
compared with `sid` through `is_for(host, sid)`; `sync` re-identifies the cache when
either changes, and `transcript_complete`, `transcript_pending` and
`find_mark_from_bottom` use the same check. The cache's public behaviour is
otherwise unchanged.

**Item 4b: tab animation keys.** `App::fx_key(&Host, session)` is the one key
(`host_id:id`) for `strip_fx`, `rail_fx`, `strip_shimmer`, `rail_shimmer`,
`title_generating` and `prompt_pulses`. Every insert/get/retain goes through it:
the fx helpers take the tab's `Host`, the strip and rail retention compares key
sets, the prompt pulse and title-generation paths key by host, and the rail's
previous-tab lookup passes the previous `Tab` so its status is read on its own
machine. Visual behaviour on a single machine is unchanged.

## Files changed

- `crates/rally-tui/src/app/mod.rs` — guarded panel close in `focus_host`;
  `fx_key`; host-keyed prompt pulse and tab close.
- `crates/rally-tui/src/app/program_status.rs` — all-machine iteration via
  `tab_status_on`.
- `crates/rally-tui/src/app/tabs.rs` — `tab_status_on` / shared
  `tab_status_in`; host-aware fx keys, active matching and retention.
- `crates/rally-tui/src/app/tab_fx.rs` — fx helpers take the tab's host; cache
  keys are `fx_key`s.
- `crates/rally-tui/src/app/tcache.rs` — cache identity is `(host, sid)`.
- `crates/rally-tui/src/app/commands.rs` — title generation keyed by host.
- `crates/rally-tui/src/app/host_tests.rs` — correction test, program-status test,
  animation-key test.
- `crates/rally-tui/src/app/tcache_tests.rs` — cache identity test.
- `crates/rally-tui/src/app/catchup225_tests.rs` — pulse assertion reads the
  host-qualified key.

## Tests

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui -- --test-threads=1`

**910 passed, 0 failed, 5 ignored.**

New tests: `focusing_another_machine_keeps_a_terminals_focus_when_no_panel_is_open`,
`program_status_covers_every_machines_tabs`, `the_cache_belongs_to_one_machines_session`,
`tab_animation_state_is_keyed_by_machine`.

## Revert checks

- Correction: unconditional `close_panel` → the focus test fails on
  `the terminal keeps the keyboard across a focus change when no panel is open`;
  restored, it passes.
- Item 3: focused-only tab filter → `program_status_covers_every_machines_tabs`
  fails, reporting only `Working { id: "ses_local", ... }`; restored, it passes.
- Item 4a: `is_for` ignoring the host → `the_cache_belongs_to_one_machines_session`
  fails on `another machine's session with the same id is not reused`; restored,
  it passes.
- Item 4b: `fx_key` returning the bare id →
  `tab_animation_state_is_keyed_by_machine` fails on
  `the same id on another machine is a different tab`; restored, it passes.

## Follow-ups

- Tab status/pulse *content* still reads the focused store in `fx_status` and
  `shows_unread_color`; only the keys are per machine now.
- `previous_route`, `panel` and `diff` are per machine as of phase 105; the
  terminal lists and `diff_memory` remain global.
