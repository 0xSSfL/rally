# Phase 88 — The live fleet: real-time state and instant switching

## What was done

Phases F1–F5 of `plan/control-plane/live-fleet.md`, the plan written after using
the fleet rail against `scraping` for real. Two things were wrong: rows
**flickered** (a chat showed while its turn ran and vanished on the next poll),
and a switch was **slow** (every poll is a relay round trip to every machine, and
`apply_switch` resolved an endpoint on the way in).

### F1 — the rail no longer drops a finished chat by accident

The flicker fix. The rail is a live board: a row is drawn while the chat is
active — busy, unread, or waiting on a permission. A chat that *was* drawn must
stay until its turn is seen, which is one more poll than its active state lasts.

As built this needed **three** fields rather than the single set the design first
proposed, because one set cannot say both "what is live now" and "what must be
drawn once more":

| field | meaning |
|---|---|
| `Fleet::rail_memory` | chats active **now**. Recomputed on every snapshot. |
| `Fleet::rail_grace` | `memory_last \ memory_now` — chats that just stopped being active. Drawn for exactly one more poll; the next poll recomputes it from the new `memory`, so the entry is gone by then. |
| `Fleet::rail_dismissed` | `(machine, chat) -> updated` of a turn the user opened **here**. That turn stops counting as news. A new turn changes `updated`, so the chat can come back. |

`FleetChat` gained `updated` (the session's `time.updated`) so a row can be
identified by *which* turn it shows, not only by its id — `rail_dismissed` keys
on it.

The distinction that this had to get right: **opening a chat means "I have seen
this turn finish", not "this chat stopped working."** So `busy` and a waiting
permission still keep their row — `ctrl+tab` must keep finding a chat that is
still running underneath you — and only the `unread` half of being active is
dismissed. An earlier version of this change suppressed the row for any active
chat and broke `ctrl+tab`; the pre-existing rail tests caught it.

All three sets are pruned with every snapshot, so a session a peer deleted or a
machine that went offline cannot keep an entry.

### F1b — the cursor keeps its row across a poll

`reanchor_or_clamp` found the highlighted row by **id alone**, so a poll that
merely grew the rail could move a focused cursor to the wrong chat (two rows, a
local one and a peer's, can share an id). It now takes the `(machine id, chat
id)` the rail was pointing at *before* the snapshot was replaced, captured by the
new `App::highlighted_chat_identity`:

- runs before the snapshot moves, so the identity is the one the user was on;
- keeps the cursor on that row when rows above it appear — its index shifts even
  though the user did nothing, and holding the index would silently re-point
  `enter` at a different chat;
- with the keyboard on the rail it only *keeps* the row; it never *re-points* the
  cursor at the open session, which stays the behaviour the focused-rail tests
  assert.

### F2 — `chat.fleetWatch` on the peer, backed by the app's own bus

`crates/rally-connect/src/fleet_watch.rs`. A watch is a `chat.fleetWatch` request
that the peer holds open: it pushes a full snapshot on every bus event
`chat::rail_event` accepts, so an idle machine sends nothing. Token deltas
(`session.text.delta`, `session.usage.updated`, …) never wake the rail.

Wiring decisions worth keeping:

- `Fleet::watch(requester)` replaced the associated `type Watch` — the seam
  `fleet_watch` consumes is one `broadcast::Receiver`, and nothing needed a
  per-implementation key type.
- The watch is started in the **transport** (`presence.rs`), not in `answer_as`:
  that layer is the one holding this machine's keypair, device list and send
  function, and a reply must be on the wire before the first push arrives. A push
  that overtook its reply would be a frame for a stream the driver has not been
  told about.
- The spawned task removes **its own** registry entry, matched on `slot` as well
  as `(requester, stream)`. Removing by `(requester, stream)` alone deleted the
  entry a *re-open had just installed*, leaving a live task nothing could close —
  that is the bug `a_reopened_watch_replaces_the_old_one_and_continues_the_cursor`
  was failing on.

### F3 — the TUI consumes the watch, and polling becomes the fallback

`FleetWatchSource`, `apply_fleet_snapshot`, `ensure_fleet_watch`. A frame and a
poll's answer take the same path (`apply_fleet_snapshot`), so the two ways of
learning the same thing cannot disagree about what the rail holds. A frame
deliberately does **not** touch `Fleet::polled`: a watch must not become the only
path. A source that cannot open a watch (an older peer, no relay this instant)
leaves the poll in charge, and `ensure_fleet_watch` is idempotent so the several
call sites — app start, after a switch, after a poll — cannot leak a stream.

Two integration defects were found by reading the wiring rather than by a test,
and both are now covered:

- **The peer never pushed.** `rally serve`'s `LivePermissions` — the `Fleet` impl
  a real deployment runs — implemented `pending` and `reply` but **not** `watch`,
  so the trait's `None` default applied: a `chat.fleetWatch` was answered with a
  snapshot and then went silent, and every driver fell back to polling. It now
  carries the app's `Bus` (`App.bus`) and answers `watch` with `bus.subscribe()`,
  which yields exactly the `Receiver<Arc<Envelope>>` the trait asks for.
- **A frame for one machine blanked the others.** The driver holds one watch
  **per machine** (`fleet-<ts>-<rand>` each), so a pushed frame names exactly one.
  Applying it through `apply_fleet_snapshot` replaced the whole snapshot, which
  took every machine that did not push in that same instant off the rail. Frames
  now go through `apply_fleet_frame`, which merges the named machines into the
  held snapshot and leaves the rest untouched (`merge_partial`). A poll still
  replaces, because it answers for the whole fleet.

### F4 — an endpoint cache, filled before the switch

`CachedEndpoint`, `Fleet::endpoints`, `resolving`, `warm_endpoints`. Every
snapshot resolves its reachable machines' endpoints in the background;
`apply_switch` then consumes one through `warm_endpoint` instead of paying the
round trip on the way in. Entries older than `ENDPOINT_TTL` are dropped, never
used.

**The connection-pool half of B1 did not land.** Warming a pool needs a seam on
`crate::api::Client` to open and hold a connection without moving the shared
`Conn`; adding one would have meant editing `crates/rally-tui/src/api/`, which
this work did not own. A switch now skips the relay round trip but still opens
its connection on the way in.

### F5 — the transcript of the chat you are about to enter

`PrewarmedPage`, `prewarmed`, `prewarming`, `PREWARM_CAP`, `prewarm_chat`,
`prewarm_rail_row`, `prewarm_fleet_lookahead`, `take_prewarmed`,
`seed_prewarmed`, `clear_prewarmed_except`. The first page is read ahead of time
with a **short-lived client minted for that machine** — never the shared one,
because `Client::set_endpoint` moves every clone and would undo the switch it was
meant to speed up.

Two invariants: a prewarmed page is consumed once (`take_prewarmed` removes it,
so a second visit re-reads), and a page for a machine the client has left is
**discarded, not shown** (`clear_prewarmed_except`, keyed on machine id —
`plan/control-plane/live-fleet.md` B3).

## Known limits (deliberate, not oversights)

- **A peer that restarts is not re-watched.** `watching()` is true while the
  driver's handle exists, so a stream the peer dropped (its process restarted, or
  it reaped the watch) leaves the rail correct through the poll but not live. The
  fix is a `Client::generation()`-style staleness marker on the handle, which this
  phase did not add; polling keeps the rail right in the meantime.
- **A re-opened machine is not watched again either**, for the same reason: the
  loop in `fleet_watch_hook` retries *opening* every pass, but the TUI only calls
  `ensure_fleet_watch` while `watching()` is false. A `close` from the peer therefore
  ends the live feed for that machine until the TUI is restarted.
- **No warm connection pool (B1's second half)** — see F4 above.
- **A push from a replaced stream is ignored.** The loop keeps the `stream` it
  holds per machine and drops a frame naming any other (`is_push` plus the stream
  compare in `commands/mod.rs`); otherwise a push still in flight from the stream
  that a re-open replaced would be applied after the loop moved past it, and would
  be acked as though the live watch had seen it.

## Files changed

- `crates/rally-connect/src/fleet_watch.rs` — the watch: `start`, `close`,
  `watching`, `Sender`, the `run` loop and its `slot`-keyed self-removal; tests
  for one frame per transition, none for a delta, close, and re-open
- `crates/rally-connect/src/chat.rs` — `ChatOp::FleetWatch` arm, `Fleet::watch`,
  `sessions_snapshot` made `pub(crate)`, dead `Opened` struct removed
- `crates/rally-connect/src/presence.rs` — starts the watch after the reply is
  sent; `handle_frame` takes an owned `Arc<dyn Fleet>`
- `crates/rally-connect/src/lib.rs` — `pub mod fleet_watch`
- `crates/rally-connect/Cargo.toml` — `rally-schema` for `Envelope`
- `crates/rally-tui/src/app/fleet.rs` — F1 (`rail_memory`, `rail_grace`,
  `rail_dismissed`, `rail_cleared`), F1b (`highlighted_chat_identity`,
  `reanchor_or_clamp`), F3 (`apply_fleet_snapshot`, `ensure_fleet_watch`),
  F4 (`warm_endpoints`, `warm_endpoint`, `retain_endpoints`),
  F5 (the prewarm set and its readers/writers)
- `crates/rally-tui/src/app/fleet_tests.rs` — the tests below
- `crates/rally-tui/src/app/mod.rs`, `tabs.rs`, `remote_notify_tests.rs` —
  `FleetChat::updated`, the hit-target plumbing
- `crates/rally/src/commands/mod.rs` — `fleet_watch_hook`, the driver side: opens
  one `chat.fleetWatch` per online machine, applies only frames naming the stream
  it currently holds, and acks only the frames it consumed (`poll_frames_peek`,
  because `rally serve`'s own loop drains the same queue)
- `crates/rally/src/serve.rs` — `LivePermissions` now carries the app's `Bus` and
  implements `Fleet::watch`; without it a `rally serve` deployment never pushed
- `plan/control-plane/live-fleet.md` — what F1 and F4 actually built

## Tests

Full workspace suite, all green:

```
TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast
  → 228 suites ok, 0 failed, 3876 tests passed
  (run twice on the final tree, including after the `stream` validation fix)
```

Crates touched, individually:

```
cargo test -p rally-tui       → 832 passed, 0 failed, 5 ignored
cargo test -p rally-connect   → 100 passed, 0 failed
```

New coverage in `fleet_tests.rs` (F1, 12 tests): a chat that finishes stays for
one poll then leaves (busy → unread → read → gone), a local chat through the same
sequence, opening a remembered remote chat removes it, a click on one removes it,
a local open through `navigate`, an offline machine drops its rows even when
remembered, a session that disappears is pruned, a poll that grows the rail does
not move the cursor, a poll that drops a remembered chat clamps without resetting.

F3/F4/F5 tests added with this phase (9):

- `a_watch_frame_updates_the_rail_without_a_poll` — a pushed snapshot draws a row
  with no `fleet_refresh` at all
- `a_source_that_cannot_open_a_watch_leaves_polling_in_charge`
- `opening_a_watch_twice_does_not_open_a_second_one`
- `a_frame_for_one_machine_leaves_the_other_machines_on_the_rail` — the
  per-machine merge. Verified to catch the bug: with the merge removed it fails
  with `["this machine", "scraping"]`, the second machine gone.
- `a_switch_uses_the_endpoint_the_poll_already_resolved` — the resolve count is
  the proof: one for the poll, none for the switch
- `a_cached_endpoint_expires_so_a_stale_password_is_never_used`
- `entering_a_prewarmed_chat_shows_its_transcript_at_once` — the store already
  holds the page, and the entry is consumed
- `a_prewarm_for_another_machine_is_discarded_on_a_switch`

`fleet_watch`'s four tests take a module-level `SERIAL` lock: `WATCHES` is a
process-wide static and cargo runs a module's tests on threads of one process, so
without it a count of open watches means whatever the other tests happen to be
doing. `closing_a_watch_stops_it` passed alone but failed in the suite for
exactly that reason.

## Verified in a real PTY

The suite proves the logic; a live fleet proves the wiring. Driven with `tmux`
against the real relay (a scratch `XDG_CONFIG_HOME` under `/var/tmp`, copied
`connect.json`, `tabs.fleet` on, and the leader rebound to `ctrl+g` because tmux
swallows `ctrl+space`):

- **The rail draws both peers.** `▾ laptop` and `▾ scraping` headers, each with its
  chats, and the busy chat's spinner animating. Sampled 12 times at a 2 s cadence:
  the row was present in **every** sample — the flicker this phase set out to fix
  did not reproduce. (One earlier sample looked like a gap; it was a spinner glyph
  the `grep` pattern did not list, not a missing row.)
- **The picker reports real counts**: `laptop online · 16 chats · 1 active`,
  `scraping online · 11 chats · 1 active`.
- **Switching is instant**: `ctrl+g e`, move, `enter`, then polling the captured
  pane every 100 ms until the header changed — **32 ms** back to `work`. That is
  the F4 endpoint cache landing (it had been warmed by the poll), not a relay round
  trip.
- **The rail re-frames correctly after a switch**: on `scraping`, the header reads
  `● scraping` and the old local machine appears as a remote `▾ work` with its own
  chats — no duplicate header for the machine we are on.
