# The live fleet: real-time state, instant switching

Design for the two things the control plane still lacks, decided after using
the fleet rail against `scraping` for real. `README.md` is the config-carrying
plan; this one is about **the rail and the switch**, which today are polled and
therefore lag.

Verified against `main` @ `6efc060` and the `wt/control-plane` branch.

## What was observed, not assumed

Driving the real rail against `scraping`:

- the rail lists a chat while its turn runs and **drops it on the next poll**
  once the turn ends — so rows flicker in and out;
- `FLEET_POLL` is `5s` (`crates/rally-tui/src/app/fleet.rs:36`), and every poll
  is a relay round trip to **every** machine (`ChatOp::Fleet`,
  `crates/rally-connect/src/chat.rs:87`);
- switching (`apply_switch`, `fleet.rs:1678`) saves, repoints, restores, and
  then **refreshes the fleet and waits** for the session list before the chat
  can open. That wait is the lag;
- the relay has **no server-initiated push**. The only inbound mechanism is the
  streaming `chat.http` frame (`chat.rs:129-158`) — a request that is answered in
  chunks, not a subscription.

So: state is sampled every 5 s, and a switch pays a round trip before it shows
anything.

## A — real-time state

### A1: a fleet watch stream

A new op, modelled on the streaming `chat.http` frame, that a peer holds open and
answers with a frame whenever a chat's state changes.

```rust
#[serde(rename = "chat.fleetWatch")]
FleetWatch {
    /// The stream the requester reads.
    stream_id: String,
    /// Bytes of this stream the requester already has (the streaming contract).
    cursor: Option<u64>,
}
```

The peer emits one frame per change, and the change is deliberately coarse —
small enough to be cheap, complete enough that the rail never needs the poll to
be correct:

```
{ op: "chat.fleet", data: { machines: [...] } }   // full snapshot, on change
```

The first frame is the current snapshot (so a watch doubles as the first poll);
each later frame is a fresh snapshot emitted when the peer's own store changes:
a turn starts, a turn ends, a permission is queued, a session is read, a session
is created or removed.

**Why a whole snapshot and not a delta.** The rail already consumes a snapshot
(`FleetSnapshot`), the merge code is one function, and a delta format needs an
ordering story against the poll. A fleet is tens of chats, a few KB; correctness
is worth more than bytes here.

**Why not reuse the poll.** A poll cannot see a change happen — it can only see
the state at sample time, which is what produces the flicker. A watch fires on
the transition itself.

### A2: the server side of the watch

The peer needs a place to observe its own store. `rally-core` already commits
every session change through `SessionEvent` ([`bus`], the event log), so the
watch subscribes to that bus and re-emits a snapshot on the events that change
what the rail draws:

| event | why the rail cares |
|---|---|
| turn started / finished | `busy` flips |
| permission queued / answered | `attention` appears and clears |
| session read (`viewed` advanced) | `unread` clears |
| session created / titled / removed | a row appears or leaves |

Events that change nothing the rail shows are filtered out, so a token delta
never wakes the rail.

### A3: the client side

`rally-tui` keeps one watch per machine instead of a timer:

- a watch is opened for each machine in the fleet and re-opened on a switch or a
  reconnect;
- a dropped watch falls back to the existing `FLEET_POLL` — **polling does not
  disappear**, it becomes the degraded path rather than the only path;
- a peer too old to know `chat.fleetWatch` answers with an error and that machine
  keeps polling, so an older peer still works.

The `FLEET_POLL` comment (`fleet.rs:32-36`) is rewritten with it: polling is now
the fallback, not the mechanism.

### A4: the rail no longer drops a finished chat by accident

Independent of A1 and cheap: a chat that was drawn stays drawn until it is read
(the `viewed >= idle` rule both `remote_status` and `local_chat` already use) or
opened, rather than leaving the moment its turn ends. Real-time state makes the
transitions correct; this makes a transition out of the rail something the user
did, not something a timer did.

**As built**, three sets rather than the one this design first proposed, because
one set cannot say both "what is live now" and "what must be drawn once more":

| field | meaning |
|---|---|
| `Fleet::rail_memory` | chats active **now** (busy, unread, waiting). Recomputed every poll. |
| `Fleet::rail_grace` | `memory_last \ memory_now` — chats that just stopped being active. Drawn for exactly one more poll, then gone, because the next poll recomputes it from the new `memory`. |
| `Fleet::rail_dismissed` | `(machine, chat) -> updated` of a turn the user opened here. That turn stops counting as news, so a peer whose `viewed` has not caught up cannot raise the row again. A new turn changes `updated`, so the chat can come back. |

The distinction that made this necessary: opening a chat means "I have seen this
turn finish", **not** "this chat stopped working". So `busy` and a waiting
permission still keep their row — `ctrl+tab` has to keep finding a chat that is
still running underneath you — and only the `unread` half of being active is
dismissed. An earlier version suppressed the row for any active chat and broke
`ctrl+tab`, which is what the pre-existing tests caught.

Pruned with every snapshot: a session a peer deleted, or a machine that went
offline, cannot keep an entry here. A machine going offline still drops its rows
— memory never resurrects an unreachable machine.

## B — instant switching

### B1: a warm endpoint per machine

`apply_switch` resolves an endpoint through `switch_env`, repoints the shared
client, then refreshes the fleet and waits for the session list. The wait is the
cost.

Keep an **endpoint cache** per machine: the resolved `Endpoint` (url, password,
lifetime) plus a warm HTTP connection pool, filled at fleet-refresh time rather
than at switch time. A switch then repoints to something already resolved and
already connected.

**As built**: the endpoint half landed (`Fleet::endpoints`, resolved by
`warm_endpoints` on every snapshot, consumed by `apply_switch` through
`warm_endpoint`, bounded by `ENDPOINT_TTL`). The **connection-pool half did
not**: warming a pool needs a seam on `crate::api::Client` to open and hold a
connection without moving the shared `Conn`, and adding one here would have meant
editing `crates/rally-tui/src/api/`, which this task did not own. So a switch
skips the relay round trip but still opens its connection on the way in.

### B2: prewarm the chat you are about to enter

When the rail cursor (or `ctrl+tab`'s next target) lands on a remote chat,
fetch that session's transcript in the background with the existing
per-session endpoint — before `enter` is pressed. Switching then renders what is
already in the store instead of opening with an empty transcript and filling it.

`ctrl+tab` is a special case worth handling: it computes its target synchronously
(`fleet_cycle`), so it can prewarm the *next* chat while you are still in the
current one, making repeated `ctrl+tab` feel immediate.

### B3: what "instant" must not break

- **Workspace restore stays.** Saving tabs, scroll and drafts on the way out is
  what makes one place work; prewarming must not skip it.
- **Never `Route::Session` a foreign id.** A prewarmed transcript is stored under
  the peer's session id, but routing stays gated on the machine being the
  connected one — the existing rule holds.
- **A stale prewarm is discarded**, not shown: the entry carries the machine id
  and is dropped if the client has moved since.

## Phases

| phase | what | proves |
|---|---|---|
| **F1** | `rail_memory` (A4) | a finished chat stays until read; a machine going offline still drops its rows |
| **F2** | `chat.fleetWatch` on the peer, bus-backed (A2) | one frame per real transition, none for token deltas |
| **F3** | the TUI consumes the watch, poll as fallback (A3) | a peer's turn ending updates the rail without waiting 5 s; an old peer still works |
| **F4** | endpoint cache + warm pools (B1) | a switch does not resolve an endpoint or open a connection |
| **F5** | transcript prewarm, `ctrl+tab` looks ahead (B2) | entering a chat shows its transcript immediately |

Each phase is independently shippable and independently testable. F1 is small
and fixes the reported flicker on its own; F2–F3 are the real-time half; F4–F5
are the instant half.

## Tests

Every phase pins its behaviour without the relay being up:

- **F1** — a chat busy then idle stays; opened or read leaves; offline machine
  drops; memory pruned when the session vanishes.
- **F2** — a `SessionEvent` that changes the rail emits exactly one frame; a token
  delta emits none; the first frame is the current snapshot.
- **F3** — a watch frame updates the rail with no poll; a dropped watch resumes
  polling; an unknown op falls back.
- **F4** — a second switch to the same machine resolves no endpoint and opens no
  connection (counted through the existing test `Handler`).
- **F5** — entering a prewarmed chat renders rows on the first frame; a prewarm
  for a machine no longer connected is discarded.

Live verification, once the phases land, on two real machines — the same shape as
`live-test-phase-67.md`, and the step to prove with a command rather than by
reading: **on `scraping`, `ss -tnp` shows one held connection per watched machine
and no 5-second polling burst.**

## Out of scope

| not doing | why |
|---|---|
| a delta/CRDT wire format | a snapshot is a few KB and one code path; deltas need ordering against the poll |
| push over the relay's group channel | it couples the rail to heartbeat cadence and has no backpressure |
| replacing polling | it is the fallback for old peers and a dropped watch, not dead code |
| real-time for local chats | they are already in-process; nothing to poll |
