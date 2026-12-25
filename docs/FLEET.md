# Fleet: manage every machine's agents from one TUI

## The problem being solved

The user runs agents on many servers. Today: SSH into each one, `tmux attach`, look at a
terminal. Two questions have no answer:

1. **Where did an agent finish?**
2. **Which agent is blocked waiting for my approval?**

`tmux` cannot answer either, because it only shows pixels. Neither can herdr — it wraps the
CLI in a PTY and guesses state by buildbox the screen.

rally can answer both, from real data, because rally owns the session, the turn and the
permission registry. Nothing here needs SSH.

## What already exists (verified, not planned)

| Piece | Where | Evidence |
|---|---|---|
| Persistent PTY daemon, survives client exit | `crates/rally-persistent-pty` | `daemon.rs`, `handoff.rs`, `attach`/`detach` |
| `rally serve` on any machine, background service | `crates/rally/src/serve.rs` | `runtime::build`, `spawn_connect` |
| Relay transport, E2E encrypted, no SSH | `crates/rally-connect` | `relay.rs`, `crypto.rs`, `presence.rs` |
| Cross-machine session list + read | `crates/rally-connect/src/chat.rs` | `ChatOp::List`, `ChatOp::Read` |
| **Turn start/end timestamps** | `crates/rally-storage/src/projector.rs` | `ExecutionStarted` → `time_busy` (:425), `ExecutionSucceeded` → `time_idle` + `idle_outcome` (:362) |
| **Live pending-permission registry** | `crates/rally-core/src/permission.rs:161` | `Permissions.pending: Mutex<IndexMap<String, Pending>>`, `.list()`, `.reply()` |
| Pending permissions over HTTP | `crates/rally-backend/src/backend.rs:1104` | `permission_request_list` reads `app.permissions.list()` |
| Permission reply over HTTP | `crates/rally-backend/src/backend.rs:1176` | `session_permission_reply` → `app.permissions.reply()` |
| Status per chat (busy / attention / unread) | `crates/rally-tui/src/app/tabs.rs:127` | `tab_status()` → `busy`, `permission`, `question`, `activity`, `error` |
| Vertical rail (left panel) | `crates/rally-tui/src/app/tabs.rs:210` | `tabs.layout: "vertical"` |
| Session carries model, cost, tokens, permissions | `crates/rally-schema/src/types.rs:292` | `SessionInfo` |

So the hard parts — a daemon, remote transport, real state — are done. The gaps are narrow.

## The three gaps

### Gap 1 — the relay can only list and read

`chat::answer(db, op)` takes a `Database` only, so it can answer `List` and `Read` and
nothing else. It cannot report status (that is `App`, not the DB for permissions) and it
cannot reply to a permission.

`presence::spawn(config, share_root, db)` passes only `db`, so the responder has no access
to `app.permissions`.

**Fix**: add `ChatOp::Fleet` and `ChatOp::Reply`, and thread the app handles from
`serve.rs` into `presence::spawn` → `handle_frame` → `chat::answer`.

### Gap 2 — the TUI knows one server

`rally_tui::api::Client` points at a single endpoint (`api/mod.rs:63`). The rail lists open
tabs of that one server. There is no concept of "another machine".

**Fix**: a machines catalog — a list of `(machine name, device id, sessions)` fetched over
the relay and shown in the rail (connected environment first, then every machine) and in
a centered picker. The TUI must not link
`rally-connect` (it would drag X25519/AES into the TUI binary and duplicate transport); the
`rally` crate already depends on both and injects a hook, exactly like the existing
`reconnect` / `restart` `EndpointHook`s (`app/mod.rs:94-103`).

### Gap 3 — one rail, many machines

The rail is built from `self.tabs`, i.e. chats opened in this client, and there is
no way to choose another machine.

**Fix**: the rail becomes a two-level list: a header for the connected environment
first, then a header per reachable machine in the fleet snapshot with that machine's
**active** chats beneath it (status dots computed from what each peer reports; a chat
that finished and was read is history and is not drawn). `ctrl+x e` opens a centered
picker — the switching surface — where choosing a machine switches the client's
endpoint, after which the first rail header names the new environment. `enter` on a
remote rail chat uses the same switch path. There is no `+ New session` row — new
chats come from `session.new`.

## Design

```
   left rail (always on)          centered picker (ctrl+x e)        relay (E2E)
   +--------------------+         +----------------------+        +--------------+
   | chats ------------ |         | Select environment   |        | sealed frames|
   | buildbox           |         | * this machine       |<------>| chat.fleet   |
   |   ! index crawl    |         |   buildbox   online  |        | chat.reply   |
   |     blocked · 3m   |         |   build box  offline |        +--------------+
   |   • ship release   |
   |     done · 1m      |         +----------------------+              |
   |                    |                    | enter                    v
   | environments ----- |                    v                 +----------+ +----------+
   | ● this machine     |       first header becomes          | rally    | | rally    |
   | ▾ buildbox         |       the chosen machine             | serve    | | serve    |
   +--------------------+                                       +----------+ +----------+
```

The left rail shows the connected environment first, then every other machine
that answers, with its **live** chats — running, waiting on you, or finished and
not yet read. A chat that finished and was read leaves the rail; so does a
machine that is offline or too old to answer, since it is not a place you can be.
Both are still reachable through `ctrl+x e`, which lists every device with its
status (that is the switching surface, and the one place a machine's `offline` /
`too old` reason is shown). With nothing live anywhere the rail keeps its
headings and shows one muted hint instead of looking broken.
`ctrl+tab` walks the chats exactly as they are drawn, so hiding a machine
renumbers them. `enter` on a remote chat in the rail uses the same switch path.
The switch adopts a directory the target machine reported (the chat being
entered, else its newest chat, else the server's default location), so later
requests — a new chat, `ctrl+x l`, the catalogs — never carry this machine's
launch directory to a peer that does not have it.

Each environment keeps its own workspace: the tabs you left open, which chat was
in front, the scroll position of each and any unsent draft. Switching back
restores all of it instead of landing on an empty Home, and a remembered chat the
server no longer has is dropped rather than routed to — an id belongs to one
machine's server, so a workspace is only ever restored for the environment it was
saved from. The state is in memory: it is not written to disk.

Keys (keyboard only, no mouse):

| Key | Action |
|---|---|
| `ctrl+x e` | open the centered environment picker |
| `up` / `down` or `j` / `k` | move the picker selection |
| `enter` | switch the environment to the selected machine (current row just closes) |
| `esc` | dismiss the picker without switching |
| `ctrl+tab` / `ctrl+shift+tab` | next / previous active chat in the rail, any machine (wraps) |
| `ctrl+space shift+e` / `R` | refresh the fleet |
| `alt+r` | focus the left rail (`j`/`k` move and wrap, `g`/`G` first/last, `1`–`9` jump to the Nth space — the number drawn on its row, `enter` opens, `esc` leaves) |
| `ctrl+space shift+b` | cycle the left panel full → compact → hidden (the right sidebar is `ctrl+space b`) |
| `up` / `down` or `j` / `k` (rail) | move the rail's chat selection |
| `enter` (rail) | open a local chat, or switch to a remote chat's machine |
| `tab` | cycle view (Cost / Tokens / Limits) in usage |
| `a` | approve the pending permission of the selected chat |
| `A` | always-approve it |
| `r` | reject |

`ctrl+tab` / `ctrl+shift+tab` walk the rail's active chats top to bottom, across
every machine, wrapping at both ends. A local chat opens in place, a remote one
switches to its machine. A machine with no switch path, or an empty rail, is a
toast rather than a silent no-op. `ctrl+tab` used to cycle the open *tabs*
(`session.tab.next`), a different list; it now walks the rail, because that is
what the panel draws and the only way to reach a chat on another machine. The
trade-off is that cycling open tabs has no key — those two commands are `none`
and live in the palette, while `ctrl+1…9` / `ctrl+x 1…0` still select a tab.

## Wire contract (frozen — both sides build against this)

Additive only: `ChatOp::List` and `ChatOp::Read` keep their current shapes and meaning.

```rust
pub enum ChatOp {
    // existing, unchanged
    List { limit: Option<usize> },
    Read { session: String },
    // new
    Fleet { limit: Option<usize> },
    Reply { session: String, request: String, decision: Decision, message: Option<String> },
}

#[serde(rename_all = "snake_case")]
pub enum Decision { Once, Always, Reject }
```

`Fleet` response (`data`):

```json
{
  "machine": { "id": "dev_abc", "name": "buildbox" },
  "sessions": [
    {
      "id": "ses_1",
      "parentID": null,
      "title": "Fix the parser",
      "model": { "providerID": "100milionseek", "id": "deepseek-v4.1-flash-free" },
      "cost": 0.42,
      "tokens": { "input": 100, "output": 20, "reasoning": 0, "cache": { "read": 0, "write": 0 } },
      "time": { "created": 0, "updated": 0, "busy": 0, "idle": 0, "viewed": 0 },
      "outcome": "succeeded",
      "directory": "/srv/app",
      "pending": [
        { "id": "per_1", "action": "bash", "resources": ["rm -rf build"], "agent": "build" }
      ]
    }
  ]
}
```

Rules the implementation must hold:

- `sessions` are the machine's **root** sessions (a subagent's session belongs to its
  parent's transcript, not to the machine's chat list), most recently updated first, capped
  by `limit` (default and minimum ceiling 500, clamped 1..=500) — the same bound `List`
  already uses. The root filter is applied in the query, so the limit counts chats, not
  children.
- The requesting device is included in the fleet. A machine's own `chat.fleet` answer is
  what makes the environment it came from a switch target again after `enter` moves the
  TUI to another machine; clients recognize their own row by the snapshot's `local_id`
  and do not draw it twice.
- `pending` is `[]` when nothing waits; never omitted, so a client can distinguish
  "no permission" from "old peer".
- `time.viewed` is the last time the user read the session, `0` when never. It is what lets a
  client tell a finished-and-read chat from a finished-and-unread one; both are numbers, like
  `busy` and `idle`, so a comparison needs no null checks. An older peer sends no `viewed` at
  all, which a client reads as `null` — "cannot tell" — and treats as unread, so a finished
  chat does not vanish off a newer client's rail just because the peer is old.
- `Fleet` on an old relay/peer that does not know the op returns a normal `ok:false`
  error string; the client shows the machine as "too old", never as empty.
- `Reply` answers `{ "ok": true }`, or `ok:false` with the permission layer's error
  (`permission not found` for an unknown or already-answered request).
- `Reply` must not trust `session`: the responder checks the request id belongs to that
  session before replying, mirroring `session_permission_reply` in `backend.rs:1176`.

## Phases

**Phase A — relay ops (unblocks the rest).** `ChatOp::Fleet { limit }`,
`ChatOp::Reply { session, request, decision }`. Responder gets the app handles.
Tests: status of a busy/idle session, status carries pending permission ids, reply
forwards to `permissions.reply`, unknown session errors cleanly.

**Phase B — fleet catalog in the TUI.** Hook-based machine source, an always-on rail
showing the connected environment first and then every reachable machine with its
live chats, and a centered picker listing every device with its status. Tests: the
rail shows every reachable machine with its live chats, `ctrl+x e` opens the picker
(where a failing machine keeps its row and its reason), and a chat that finished and
was read leaves the rail.

**Phase C — act remotely.** `a`/`A`/`r` reply to a permission on another machine; the row
clears its warning when the reply lands.

**Phase D — no-SSH docs.** Document `rally serve` + `rally connect setup` on each server,
replacing the tmux+ssh workflow. See below.

---

# Managing agents on many machines

This replaces the tmux + SSH routine. Nothing here uses SSH: every machine talks to a
relay you host yourself, and every payload is sealed end-to-end.

## The three pieces

```
rally relay          one server, somewhere always-on
rally serve          one per machine (the managed background service)
rally                the TUI you actually look at
```

## 1. Host the relay once

Pick one always-on host and start the relay there:

```sh
rally relay --hostname 0.0.0.0 --port 7788
```

Put it behind TLS (a reverse proxy, or a firewall rule plus a VPN) before using it over the
public internet — the relay never sees plaintext, but it does see device ids and timings.

Verify it answers:

```sh
curl -s -o /dev/null -w '%{http_code}\n' http://<relay-host>:7788/
# 404 is the expected answer: the relay only serves /v1/*
```

## 2. Sign each machine in

On every machine, including the one you work from:

```sh
rally connect setup --relay https://<relay-host> --name <short-name>
```

`setup` reports which agent CLIs are installed on that machine. The account key defaults to
your `gh` identity (`gh:<id>`), so every machine signed in to the same GitHub account joins
the same fleet automatically. Pass `--account <key>` to join a shared key instead — repeat
the flag to join several.

Check it from any machine:

```sh
rally connect devices
```

## 3. Run `rally serve` on every machine

The managed service is what answers the fleet: it owns the sessions, the permission
registry and the database.

```sh
rally serve            # foreground, useful for the first run
rally service start    # or as the managed background service
rally service status
```

A machine must have polled the relay within 15 seconds (`ONLINE_WINDOW_MS`) or it shows as
offline. That is what "online" means here — not ping, but "its `rally serve` is alive and
talking to the relay".

## 4. Use it

Enable the machine source in `~/.config/rally/cli.json`:

```json
{ "tabs": { "layout": "vertical", "fleet": true } }
```

`tabs.fleet` alone is enough: with no relay/Connect setup the rail is the local-only
panel. The two sections are separated like herdr's panel: **chats** at the top (the
active chats, two-line rows — status glyph + title, then `working · 3m · $0.42` —
with one blank row between chat blocks so they breathe, grouped under a machine
sub-heading when more than one machine is shown), and
**environments** pinned to the bottom of the rail (the machines, connected first, with
rollup counts and the current marker), with a blank gap between the sections when the
rail has room; at small heights the environments stay visible and the chats scroll.
Navigation follows the visual order — chats first, environments last, wrapping at both
ends — and in rail focus `1`–`9` jump to the Nth chat. Selecting an environment
switches to that machine. The selected row is a filled background block across both
its lines. With one machine the chats section drops its per-machine sub-heading — the
environments row at the bottom already names it, so `this machine` is never said
twice. Two more keys shape it:
`tabs.fleet_sort` is `"chats"` (default; chats grouped under their machine; the legacy
value `"spaces"` still reads as this) or
`"priority"` (one flat chats list, blocked > done > working > idle, titles prefixed
with their machine), and `tabs.rail` is the left panel's starting shape — `"full"`
(default), `"compact"` (status glyphs only) or `"hidden"`. At runtime
`ctrl+space shift+b` (`session.rail.toggle`) cycles full → compact → hidden and
remembers the choice; it is distinct from `ctrl+space b`, which toggles the *right*
session sidebar. Headings and environment rows carry a state rollup
(`chats · 1 blocked · 2 working`, `buildbox · 1 blocked`) — except that a
single-machine all-idle rail says `· N idle` once, on the `chats` heading, instead of
repeating it on the environment row — and every chat is a
two-line row: title, then `working · 3m · $0.42` (state, its age, spend; ages keep
ticking while the rail is idle/done, checked once a second and redrawn when a label
changes). `alt+r` only focuses a rail that is actually drawn, so a hidden or
too-narrow panel can never trap the keyboard. The plain
vertical tab rail (fleet off) gets the same treatment: a `sessions · N · …` heading
rollup and a state/age second line under each tab.

The left rail then shows every machine's **active** chats at the top, with the
connected environment first in the environments list at the bottom. A chat is active when a turn is running, something waits on
you (an approval or a question), or it finished and has not been read. Having a tab
open does *not* keep it there: a finished-and-read chat is history and leaves the rail,
so the rail always shows what is live rather than everything you ever opened. Reading a
chat is what removes it, which is why one that has just finished still shows once. Every
chat remains reachable from the session list (`ctrl+x l`). A machine with nothing active
gets no sub-heading under `chats`, and if no machine has anything active the `chats`
heading stays with a single muted line, `nothing running · ctrl+x l for all chats`, which
cannot be selected — the `environments` list always stays, because that is how you
switch. Rows carry real state, not scraped text:

| Indicator | Meaning | Source |
|---|---|---|
| working | a turn is running now | `time_busy` set, `time_idle` older |
| **needs you** | a permission request is waiting | the machine's live `Permissions.pending` |
| question | the agent asked something | pending form |
| done / failed | the last turn finished | `idle_outcome` |
| unread | finished since you last looked | `time_idle` > `time_viewed` |

Each chat draws its status glyph and title, then — on a line of its own under the
title — its state, age and cost (`working · 3m · $0.42`), muted and indented to the
title's column. That line is context, never a selection: the arrow keys go to the
chat above it.

The rail sizes itself to its content: the default width is the longest visible line
(machine names, headings, titles, model sublines) plus its margins, so a quiet fleet is
narrow and a chat with a long title gets the room it needs. It never goes below 22
columns and never past 72 or `terminal − 44`, so the transcript keeps a readable minimum.
Dragging the handle stores a width of your own and stops the auto-sizing; double-clicking
the handle returns to auto. The mode is remembered in the `layout` keyed store alongside
`verticalTabsWidth`, so it survives a restart.

Rows that need you or finish also raise a **desktop notification** for the other machine's chat
("rally · `<machine>` · `<chat>`"), using the same `attention.notifications` setting as local
sessions. `attention.remote` (default `true`) turns the cross-machine half off; alerts only fire on a
transition between two fleet polls, so the first snapshot does not ring for every chat at once. Setup
and the terminal/sound requirements are in
[Notifications and sounds](USAGE.md#notifications-and-sounds).

The centered `ctrl+x e` picker lists the same machines, one row each with status
and chat count; it is the switching surface. Keys, all keyboard:

| Key | Action |
|---|---|
| `ctrl+x e` | open the environment picker |
| `↑` / `↓` or `j` / `k` | move the picker selection |
| `enter` | switch to the selected machine (current row just closes the picker) |
| `esc` | dismiss the picker without switching |
| `a` | approve the waiting permission |
| `A` | approve and remember it |
| `r` | reject |
| `ctrl+x shift+e` / `R` | refresh the fleet |

## Why this beats tmux

tmux shows you a screen and nothing else. To know whether an agent finished you read the
scrollback; to know whether it is blocked you read it again. With twenty agents across six
machines that is the whole job.

rally answers both from the state it already owns:

- **Where did it finish?** `time_busy` → `time_idle` with an `idle_outcome`, written by the
  session projector on every execution start and finish.
- **Does it need access?** the permission registry is a live map of requests waiting for a
  decision. The rail reads it directly, and approving from your laptop releases the waiting
  turn on the server.

And because a session is a row in a database rather than a process attached to a terminal,
closing your laptop does not kill the agent — it keeps working, and the rail shows its
result when you come back.

## Limits worth knowing

- **Providers without a quota endpoint cannot be predicted.** The router is reactive: it
  fails over on `rate_limit`, `auth`, `overloaded`, `unreachable` or `timeout`, not before.
  Only OpenCode Console reports a remaining allowance.
- **A permission can only be answered while its turn is still waiting.** Once the request is
  gone the reply returns `permission not found` rather than pretending it worked.
- **An old peer shows as "too old", never as empty.** A machine running a build without the
  fleet ops says so, so an empty list never means "no agents" when it really means "this
  machine cannot answer".
