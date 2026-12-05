# Phase 100 — a switch swaps the view instead of tearing it down, and the rail gets its keys

Multi-environment tabs, M5 (`plan/control-plane/multi-env-tabs.md` §4/§5).

## What was done

- **5a — the environment path stops destroying.** `apply_switch` was `save_workspace` →
  `focus_host` → `clear_switched_state` → `restore_workspace`; that wipe is the blank rail and the
  ~3.7 s refill. It is now `save_workspace` → `focus_host` → restore the target's *own* view, and
  `clear_switched_state` is **deleted** — with a store per host it had nothing left to do. Both the
  environment rows and opening a chat on a peer go through one `enter_host_with` swap, so they
  cannot disagree.
- **5b — the workspace is per host.** `Fleet::workspaces` is keyed by `HostKey`, not by the
  environment name, so a peer that reports a new name is still the same machine. `save_workspace`
  remembers the focused machine's tabs/open chat/scroll/drafts; `restore_workspace` adopts them
  after focus. A machine visited for the first time has no workspace and starts with an empty view.
- **5c — views and drafts are keyed by `(HostKey, String)`.** The read/write surface is three small
  accessors (`view_of`, `view_mut_of`, `view`/`draft`/`take_draft`/`put_draft`) over a `ViewKey`
  alias, and the compiler drove the ~46 call sites. A session id is only meaningful on one machine,
  so scroll and drafts can no longer carry across servers.
- **5d — the rail's keyboard cursor is reachable.** `fleet.focus` was never set outside tests, so
  `j`/`k`/`enter`/`r`/`esc` were dead. A new binding, **`alt+r`** (`fleet.rail`, "Focus the fleet
  rail"), turns it on with the cursor on the open chat's row; `alt+r` again or `esc`/`q` leaves and
  the prompt gets the keys back. `enter` now also leaves the rail (`fleet_switch` clears focus).

## Files changed

- `crates/rally-tui/src/app/mod.rs` — `ViewKey`; `views`/`drafts` keyed by it; accessors; `view`, `put_draft`/`take_draft` in `navigate`.
- `crates/rally-tui/src/app/fleet.rs` — `apply_switch` rewritten without the wipe; `enter_host`/`enter_host_with`; `save_workspace`/`restore_workspace` per host; `clear_switched_state` and `current_env_key` deleted; `fleet_switch` clears focus; `fleet_key` toggles on `fleet.rail`; `open_remote_tab` uses `enter_host`.
- `crates/rally-tui/src/keymap/defs.rs` — `fleet.rail` = `alt+r`.
- `crates/rally-tui/src/app/commands.rs` — the `fleet.rail` command.
- `crates/rally-tui/src/app/input.rs` — `fleet.rail` in the global command list; the rail comment corrected.
- `crates/rally-tui/src/app/{view,copy_mode,input,panel,tcache,commands,restore}.rs` — view/draft reads through the accessors.
- `crates/rally-tui/src/app/{tests,fleet_tests,fuzz_tests,catchup225_tests,catchup227_tests,tcache_tests,host_tests}.rs` — fixtures through the accessors; three workspace tests re-pinned to "kept, not wiped"; two keymap count guards 254 → 255; four new M5 tests.
- `crates/rally-tui/src/{keymap/mod.rs,app/prefix_tests.rs}` — the definition count.

## Tests

- `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui -- --test-threads=1` — **877 passed, 0
  failed, 5 ignored, EXIT=0**. (An earlier run on the same branch reported one red,
  `perf::perf_flood_keys_responsive`, a p95 key-latency budget of 500 ms under debug; it passes in
  isolation and did not recur.)
- `TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast` — **4019 passed, 0 failed,
  EXIT=0**.

## Live proof

Release binary in tmux against the real fleet (`scraping` reachable, `laptop` offline), scratch
project outside `$HOME`:

- **(a) a switch no longer blanks the rail.** Sampling the rail's top twelve lines every 50 ms
  across `ctrl+space e` → `j` → `enter` gave a run of **5 → 7 non-blank lines, minimum 5, never
  empty** (263 samples).
- **(b) `alt+r` focuses the rail and its keys work.** After `alt+r` a typed `zz` is **swallowed**
  (the rail owns the keyboard), which is the live proof that `fleet.focus` is on. `enter` on a
  peer's chat row moved the header to `● work` while `▾ scraping` stayed listed — the machine we
  came from kept everything.
- **The auto-open defect, found from that report, fixed and re-proved live.** `open_remote_tab`'s
  already-reachable branch (a client minted by `warm_endpoints` — the *normal* case on a warm
  fleet) never fetched the target's session list, so a chat that could only be remembered was never
  opened. The fetch decision is now one predicate, `App::needs_host_sessions(chat)` ("the focused
  store does not hold it"), asked on **both** branches. Re-run live: `alt+r` → `j` → `enter` on an
  active `work` chat row opened that transcript with the header on `● work` and `▾ scraping` still
  listed. The fleet had **no active chat** (every `scraping` chat was read and idle, checked with
  the real `time_busy > time_idle` rule), so one was made genuinely unread in the database and
  reverted afterwards.
- **The test for that defect now bites.** A first version asserted `needs_host_sessions` (a store
  property) and then called `adopt_switched_sessions` by hand, so it passed with the fix removed.
  The fetch decision is now observable: `App::host_session_fetches` is incremented in
  `fetch_host_sessions` before the spawn, and the tests assert the counter. Removing the warm
  branch's fetch fails the test with `left: 0, right: 1`; restoring it passes.

## Follow-ups this round

- **Tabs are scoped by machine, not by directory.** The list used to be filed under the focused
  machine's `cwd`, which is per host now: two machines' tabs collided on one key, and a restart on
  another machine did not find them. They persist under a `hosts` map keyed by the host id, the old
  `cwd` map is read once as a fallback, and saving on one machine leaves the other machines' slots
  alone. A save/reload round-trip test fails on the old key and passes on the new one.
- **`fleet.env` / `fleet.env_id` are a projection, not a second source.** `App::host` is the
  authority; `focus_host` is their only writer and copies both from the host it focuses. They stay
  because three call sites read them without a `Host` in hand (the rail header, `on_this_machine`,
  `health`), and their doc says so.

`alt+r` is sendable through tmux (`send-keys -H 1b 72`, or `M-r` where the terminal maps it) — unlike
`ctrl+tab`, which tmux rewrites.

No assertion was weakened. Three tests that pinned the old wipe now pin "kept, and the focused
machine shows only its own", which is a stronger statement than "everything was cleared".
