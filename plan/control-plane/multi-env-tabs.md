# Multi-environment tabs: stay on your machine, open any machine's chat

> **Status: implemented.** M1–M7 are built; M7 is on `feat/cross-env-tabs`, being
> validated. `program_status` remains focused-only, and the transcript cache,
> `previous_route`, the panel and the diff view are still keyed globally.

## The problem, from the user

> "I can exist in `work` and at the same time open the `scraping` chat in a
> different env, because I'm the control place."

Today they cannot. Switching environments is a **move**, not an **open**: the
whole TUI relocates to the peer, and everything about the machine you left —
tabs, transcript, drafts, scroll — is torn down and saved to a workspace file.
Coming back pays the same cost again.

Two concrete symptoms follow from that, both reproduced:

1. **A switch blanks the rail.** `apply_switch` calls `clear_switched_state()`
   (store, tabs, views, transcript cache, drafts) and *then* asks the new
   server for its session list asynchronously. Between the wipe and the fill the
   rail draws nothing. Measured with a 50 ms sampler: an empty frame, then a
   refill ~3.7 s after the keypress.
2. **The open chat's row vanishes.** `FleetChat::is_active()` is
   `busy || attention || unread`. Opening a chat marks it viewed on the server,
   so it stops being active and its row leaves the rail. The chat you are
   sitting in has no row.

## Why this is not a patch

One connection, and every clone shares it:

```rust
// crates/rally-tui/src/api/mod.rs:63
pub struct Client {
    conn: Arc<RwLock<Conn>>,   // one server
    generation: watch::Sender<u64>,
    pub directory: String,
}

pub fn set_endpoint(&self, endpoint: &Endpoint) {
    *conn = Conn::new(&endpoint.url, ...);   // moves EVERY clone
    self.generation.send_modify(|g| *g = g.wrapping_add(1));
}
```

`App::client` is `Client`, so "which server am I talking to" is a single global
fact. `Route::Session(id)` carries no machine, `Store` is keyed by bare session
id, and `tabs: Vec<String>` is bare ids. Nothing in the model can express
"this tab lives over there while I am here".

## The key insight: the primitive already exists

The codebase already mints **per-machine clients** in two places, and says why:

- `gather_remote_factory` (`app/fleet.rs:525`): *"Clones of `App::client` would
  share its swappable `Conn`, so a switch mid-gather would redirect reads to the
  wrong peer; a fresh Client pins each machine's endpoint for the life of its own
  request."*
- `prewarm_chat` (`app/fleet.rs:1017`): *"A private client: it owns its own
  `Conn`, so reading here cannot move the app's shared one the way
  `Client::set_endpoint` would."*

So a machine-pinned client is a solved, proven pattern. B generalises it from
"one request" to "one tab, for as long as the tab is open".

## The shape

### 1. A machine-scoped address in the model

Introduce a `Target` that names a **place**, and thread it through the three
things that are currently global:

```rust
/// Which machine a thing belongs to. `None` is the machine this TUI started on
/// (the local service); `Some(id)` is a fleet device reached through the relay.
pub struct Host { pub id: Option<String>, pub name: String }
```

- `Route::Session(Host, String)` — a route names the machine and the session.
- `tabs: Vec<(Host, String)>` — a tab remembers where it lives.
- `Store` stays keyed by session id (ids are globally unique in practice) but
  gains `pub host: Host` so a store instance is *the view of one server*. Keep
  one `Store` per machine that has an open tab: `stores: HashMap<HostKey, Store>`.

Session ids are UUID-ish with a device prefix (`ses_df71dacacffe...`), so
collisions across machines are not a practical hazard — but do not *depend* on
that for correctness of routing; depend on `Host`.

### 2. Per-machine clients, held not minted

```rust
// in App
clients: HashMap<HostKey, Client>,   // one pinned client per machine with an open tab
```

`App::client` remains as **the client for the focused tab's machine**, so the
~110 existing `self.client` uses keep working unchanged. That is the whole trick
for keeping this change tractable: the call sites do not move, the *resolution*
of `self.client` becomes a lookup.

`apply_switch` stops moving the client. It either focuses a tab that already
exists, or opens a new tab on the target machine, minting that machine's client
once (from `switch_env`'s endpoint — cold resolve, warm via `Fleet::endpoints`).

### 3. One event stream per machine, tagged

`api::sse::run` is bound to `client.generation()`. With N machines there are N
long-lived streams, so `SseMsg::Event` must carry the machine:

```rust
Event { host: HostKey, event: Box<Event> },
```

The app routes it to `stores[host]`. The `generation` counter keeps its one
existing job (reattach when *that* client's endpoint is replaced), and stops
being "the app moved".

**Who starts the second stream.** Today exactly one is spawned, in
`crates/rally-tui/src/lib.rs:275` (`tokio::spawn(api::sse::run(client, stx, retry))`),
and it survives a move only because it holds a clone of `Client` and reattaches
when the shared `Conn` is swapped. The `App` cannot spawn another: the channel
and runtime wiring live in `lib.rs`, not in `App`. So `TuiOptions` gains a hook

```rust
pub spawn_stream: Option<Arc<dyn Fn(Host, Client) + Send + Sync>>,
```

provided by `lib.rs` (it closes over `stx`), and the app calls it the first time
a host is focused and has no stream. Headless construction (tests) leaves it
`None`: stores are then fed directly, exactly as the existing tests do.

### 4a. The working directory is per machine too

`self.opts.directory` is global, and it is what a new chat, `ctrl+space l` and
the catalog reads carry. With two machines that is wrong: `work`'s repo path
means nothing on `scraping`. `apply_switch` already calls `switch_directory` /
`adopt_directory` to move it; under multi-host that becomes a per-`Host`
directory stored beside the store, and `location_dir()` resolves through the
focused host.

### 4. The rail becomes a jump, not a move

`ctrl+tab` / the rail's `enter` on a remote chat:
- not focused on that machine → **open/focus a tab** for it (no teardown of
  anything else);
- already focused there → focus it.

`clear_switched_state` and `restore_workspace`/`save_workspace` are **deleted**
for this path. They exist only to make a destructive move survivable. Keep a
narrower `save_tabs` that persists `(host, session)` pairs.

### 5. What "the local machine" means now

`switch_env_hook` already special-cases `m.id == config.device.id` to reach the
local `rally serve` directly. That logic stays, but "local" becomes just one
entry in the `Host` map rather than the special global default.

## 6. The final shape (M7)

One tab list for the whole fleet. `App::tabs` is `Vec<Tab>` with `Tab { host, id }`: a
tab's identity includes the machine, so the same session id open on two machines is
two tabs, and every comparison (the active tab, a click target, the `ctrl+tab` cycle,
persistence) uses `(host, id)`, never the id alone.

Focus swaps the *addressing*, not the list: `focus_host` moves `App::client`,
`App::store` and the working directory to the target machine, while the tab list, the
recently closed list, views and drafts stay whole. `enter_host_with` stashes the
leaving prompt under `(host, id)`, remembers that machine's open chat in
`Fleet::last_open`, and reopens it on return when its store still has it. If it does
not, the chat is parked in `Fleet::restore_open` *addressed to that machine* until its
session list confirms it (or reports it gone). `Fleet::Workspace`, `save_workspace` and
`restore_workspace` are gone.

Each tab renders, titles and details from its own machine's store
(`store_for(&tab.host)`), and a tab that is not the focused machine's is labelled
`{machine} · {title}`. Persistence writes one slot per machine and reads every slot
back into the one list (`tabs.scope == "global"` keeps a single list), so a restart
restores tabs across all machines and an old save still loads.

## Migration order (each step shippable)

| step | what | proves |
|---|---|---|
| **M1** | `Host` type + `clients` map + `Router::Session(Host, id)`; `App::client` resolves from focus | one machine still behaves exactly as today (whole existing suite green) |
| **M2** | per-machine `Store` map; keep the focused store in `App::store` | two machines' sessions coexist in memory; ids do not cross |
| **M3** | per-machine SSE with `host` on every `Event` | an event from machine A never lands in machine B's store |
| **M4** | rail `enter`/`ctrl+tab` opens a tab on the peer instead of switching | staying on `work`, a `scraping` tab opens and streams |
| **M5** | delete `clear_switched_state` + workspace save/restore for the switch path | no blank frame on open; no 3.7 s teardown |
| **M6** | rail keeps the focused chat's row; dismiss on a *new* turn | the chat you are in stays on the rail |
| **M7** | one fleet-wide tab list: a tab carries its machine, focus swaps client/store/directory only, persistence stays per host | entering a machine never swaps the tab list; a `scraping` tab shows scraping's title and stays clickable from `work` |

M1–M3 are invisible refactors that must not change behaviour. M4 is the user
visible win. M6 is the small fix from option A, folded in because it is the same
complaint. M7 is what makes more than one machine's tabs usable at once.

## What must NOT break (B3-style constraints)

- **Never route a foreign id.** `Route::Session(host, id)` is the rule: a tab
  renders only against `stores[host]`. A missing store reads as loading, never as
  another machine's transcript.
- **Tab restore stays meaningful.** Tabs, scroll and drafts persist per machine;
  reopening the TUI merges every machine's saved slice into one list.
- **Sessions, files, shells stay on the server.** This plan moves *views*, not
  work. Executing a turn still happens on the machine that owns the session.
- **The turn's provider config still travels** (`ChatOp::TurnConfig`) — a chat on
  `scraping` driven from `work` still uses `work`'s config, per the existing
  control-plane phases (A1/A2, landed).
- **A machine going offline** hides its rows and marks its tabs, but does not
  destroy other machines' state.
- **Old peers.** A peer without a watch is still polled; nothing here changes the
  wire.

## Tests

- **M1** — the full existing `rally-tui` suite green with no behavioural diff.
- **M2** — two stores, same session id shape, distinct content; routing by
  `Host` never crosses.
- **M3** — an event addressed to A applied while B is focused; B's store
  untouched; A's updated.
- **M4** — with two machines faked, `enter` on a remote chat adds a tab and does
  **not** clear the other machine's tabs or store.
- **M5** — no `clear_switched_state` call remains on the open path (the function
  is gone); opening a remote chat leaves `App::store` for the other machine
  intact.
- **M6** — the focused chat has a rail row even when `idle == viewed`; a new turn
  (`updated` changes) makes it unread news again.

Live proof, on the real fleet: sitting in `work`, `ctrl+tab` to a `scraping`
chat, reply to it, `ctrl+tab` back — neither tab is torn down, and `ss -tnp`
shows one held relay connection per machine with an open tab.

## Out of scope

| not doing | why |
|---|---|
| running two turns' *execution* on one machine for another | execution already stays on the owning server |
| merging the rail into a single global tab list | the rail is a board; tabs are what you have open |
| a delta/CRDT protocol | unchanged: snapshots over the relay |
