# Phase 99 — opening another machine's chat keeps everything you had open

Multi-environment tabs, M4 (`plan/control-plane/multi-env-tabs.md` §4). The user-visible half.

## What was done

Before this phase, opening a remote chat **moved** the TUI: `apply_switch` saved the workspace,
called `clear_switched_state()` (store, tabs, views, transcript cache, drafts), and restored the
peer's workspace — so the machine you left was torn down and coming back paid for it again. Now the
rail's `enter` (and the click, and `ctrl+tab`) on a **chat** row focuses that machine and opens the
chat, and nothing else is touched.

- **`tabs: Vec<Tab>`** (`App::tabs`, `App::closed_tabs`, `Fleet::Workspace`). `Tab { host, id }` is
  the design's `(Host, String)` kept named so a host cannot be read as an id. `has_tab`/`tab_of`/
  `tab_ids`/`set_tabs` are keyed by the **focused machine**, so a peer's session id is never "open
  here". Persisted as `{ sessionID, host }`; an older entry with no host loads as this machine's.
- **`navigate` focuses the route's host first.** A `Route::Session(host, _)` whose machine is not
  focused calls `focus_host` (endpoint already minted; never re-resolved) before anything reads
  `self.store`/`self.client`. A machine with no client is a caller bug and the route is refused.
- **`open_rail_chat` → `open_remote_tab`.** Mints/uses the machine's client (warm endpoint, else the
  switch hook), focuses it, seeds the peer's store from the fleet snapshot's own `SessionInfo`, and
  routes. It does **not** call `clear_switched_state` or `restore_workspace`. `open_chat_on` never
  builds a route for an id no store holds.
- **`focus_host` names the machine in the rail** (`fleet.env`/`fleet.env_id`) so the rail draws one
  header per machine, and maps the snapshot's `local_id` back to `Host::local` — one machine, one host.
- **Background events drive their effects** through `clients[host]`: `SessionSync`, `MessagesSync`,
  `PendingSync`, `MessageGet` read that machine's server and write that machine's store. `ActiveSync`,
  `LocationSync`, `Catalog` describe the focused surface and are left to the focused path.
- **Environment rows keep switching** (`fleet_activate` → `apply_switch`): that row still means "go
  there", so the picker and workspace restore behave exactly as before.

## Files changed

- `crates/rally-tui/src/app/mod.rs` — `Tab`; `tabs`/`closed_tabs` typed; `navigate` focuses its host; `focus_host` labels the rail; `run_background_effects`; tab helpers.
- `crates/rally-tui/src/app/fleet.rs` — `open_remote_tab`, `open_chat_on`, `snapshot_session`; `fleet_host` folds `local_id` to the local host; `Workspace` holds `Tab`s.
- `crates/rally-tui/src/app/tabs.rs` — strip/rail/menu read `Tab`s by id.
- `crates/rally-tui/src/app/commands.rs` — `session.tab.*` (next/previous/select/reopen) carry the tab's host.
- `crates/rally-tui/src/app/{program_status,workspace,input,selection}.rs` — tab reads by id, filtered to the focused machine.
- `crates/rally-tui/src/app/{tests,fleet_tests,fuzz_tests,catchup225_tests,selection}.rs` — tab fixtures through `set_tabs`; remote-open assertions moved from `restore_open` to the route+host.
- `crates/rally-tui/src/app/host_tests.rs` — four M4 tests.

## Tests

- `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui -- --test-threads=1` — **869 passed, 0 failed,
  5 ignored** (865 before this phase + 4 new). No assertion weakened: the tests that pinned the old
  switch contract now pin the new one, and each still proves its original property (the hook is
  asked once, the foreign id is titled and addressed on its own machine, a chat with no path toasts).
- `TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast` — see the run recorded with this
  branch; the only reds are the known parallelism flakes (render budgets, `rally-core`
  local-provider timings, e2e signal timing), each green in isolation.

## Live proof

Driven with the release binary in tmux against the real fleet (relay reachable; `laptop` offline):

- `ctrl+space e` listed `scraping online · 11 chats` and `work online · 24 chats · 3 active`.
- `enter` on the **`scraping` environment row** switched, header `● this machine` → `● laptop`, and
  the rail then listed `▾ work` — environment rows still behave as before.
- Opening a `work` chat, switching to `scraping`, and back to `work` left that chat **open with its
  transcript already rendered** — no blank frame and no ~3.7 s refill, which is the teardown M4 removes.
