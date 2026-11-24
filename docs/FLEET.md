# Fleet: manage every machine's agents from one TUI

## The problem being solved

The user runs agents on many servers. Today: SSH into each one, `tmux attach`, look at a
terminal. Two questions have no answer:

1. **Where did an agent finish?**
2. **Which agent is blocked waiting for my approval?**

`tmux` cannot answer either, because it only shows pixels. Neither can herdr — it wraps the
CLI in a PTY and guesses state by scraping the screen.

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
first, then a header per machine in the fleet snapshot with that machine's chats
beneath it (status dots computed from what each peer reports). `ctrl+x e` opens a
centered picker — the switching surface — where choosing a machine switches the
client's endpoint, after which the first rail header names the new environment.
`enter` on a remote rail chat uses the same switch path. There is no
`+ New session` row — new chats come from `session.new`.

## Design

```
   left rail (always on)          centered picker (ctrl+x e)        relay (E2E)
   +--------------------+         +----------------------+        +--------------+
   | ▾ this machine     |         | Select environment   |        | sealed frames|
   |   * fix parser  3m |         | * this machine       |<------>| chat.fleet   |
   | ▾ scraping         |         |   scraping   online  |        | chat.reply   |
   |   ! index crawl    |         |   build box  offline |        +--------------+
   | ▾ build box        |         +----------------------+              |
   |   · ship release   |                    | enter                    v
   +--------------------+                    v                 +----------+ +----------+
                                  first header becomes        | rally    | | rally    |
                                  the chosen machine          | serve    | | serve    |
                                                              +----------+ +----------+
```

The left rail shows the connected environment first, then every other machine
with its chats, so you can see other machines' agents from your own machine.
`ctrl+x e` opens the picker, the switching surface: `enter` there switches the
client's endpoint, and the rail's first header becomes that machine's name.
`enter` on a remote chat in the rail uses the same switch path. The switch
adopts a directory the target machine reported (the folder that environment was
last working in when the peer still has a chat there, else the chat being entered,
else its newest chat, else the server's default location), so later requests — a
new chat, `ctrl+x l`, the catalogs — never carry this machine's launch directory to a
peer that does not have it.

Each environment has its own **workspace**, remembered across switches: its open
tabs in order, the open chat, each tab's scroll position, prompt drafts and the
rail's cursor and scroll. Switching saves the workspace you are leaving and
restores the one you are entering, so `scraping` looks the way you left it and
this machine looks the way you left it, with nothing shared between them. The
workspace is local UI state — written to `rally`'s own
`<state>/<channel>/tui/environments.json`, keyed by the machine's relay device id,
never sent to a peer (`App::save_workspace` / `App::restore_workspace`). The
server is the authority: a tab whose chat that machine no longer has is dropped
on restore, and an environment you never opened starts cleared.

Keys (keyboard only, no mouse):

| Key | Action |
|---|---|
| `ctrl+x e` | open the centered environment picker |
| `ctrl+n` | next **active** chat of any machine — this one or a peer's — wrapping at the end |
| `ctrl+1` … `ctrl+9` | jump straight to entry 1–9 of that same list (out of range: nothing) |
| `up` / `down` or `j` / `k` | move the picker selection |
| `enter` | switch the environment to the selected machine (current row just closes) |
| `esc` | dismiss the picker without switching |
| `ctrl+x shift+e` / `R` | refresh the fleet |
| `up` / `down` or `j` / `k` (rail) | move the rail's chat selection |
| `enter` (rail) | open a local chat, or switch to a remote chat's machine |
| `tab` | cycle view (Cost / Tokens / Limits) in usage |
| `a` | approve the pending permission of the selected chat |
| `A` | always-approve it |
| `r` | reject |

`ctrl+n` and `ctrl+1`…`ctrl+9` are the fleet's own keys only in the base view:
a dialog, an autocomplete, a permission or form prompt, the composer and a
focused panel all keep them while they are open (the worktrees dialog keeps
`ctrl+n` for a new worktree, for instance). `<leader>1`…`<leader>9` are a separate
key and still select a session tab.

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
  "machine": { "id": "dev_abc", "name": "scraping" },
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
showing the connected environment first and then every machine with its chats, and a
centered picker listing the same machines. Tests: the rail shows every machine with
its chats, `ctrl+x e` opens the picker, a failing machine keeps its own row with a
reason.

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

The left rail then shows the connected environment first, then every other machine
with its **active** chats. A chat is active when a turn is running, something waits on
you (an approval or a question), it finished and has not been read, or it is a local
chat open in a tab here; a finished-and-read chat is history and leaves the rail. A
machine with nothing active gets no header under `agents`, and if no machine has
anything active the `agents` heading is omitted entirely — the `environments` list
always stays, because that is how you switch. Rows carry real state, not scraped text:

| Indicator | Meaning | Source |
|---|---|---|
| working | a turn is running now | `time_busy` set, `time_idle` older |
| **needs you** | a permission request is waiting | the machine's live `Permissions.pending` |
| question | the agent asked something | pending form |
| done / failed | the last turn finished | `idle_outcome` |
| unread | finished since you last looked | `time_idle` > `time_viewed` |

Each chat draws its title, then — on a line of its own under the title — its model and
cost (`deepseek-v4.1-flash-free · $0.42`), muted and indented to the title's column.
That line is context, never a selection: the arrow keys and the mouse both go to the
chat above it, and it is omitted when the peer reported neither.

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
| `ctrl+n` | next active chat of any machine, wrapping at the end |
| `ctrl+1` … `ctrl+9` | jump to entry 1–9 of that same active-chat list |
| `↑` / `↓` or `j` / `k` | move the picker selection |
| `enter` | switch to the selected machine (current row just closes the picker) |
| `esc` | dismiss the picker without switching |
| `a` | approve the waiting permission |
| `A` | approve and remember it |
| `r` | reject |
| `ctrl+x shift+e` / `R` | refresh the fleet |

`ctrl+n` is the one-key way across machines. It walks the **same** list the rail
draws, filtered to active chats: this machine's chats first (newest first), then
each other machine in snapshot order with its chats in the order the rail shows
them. A machine with nothing active contributes no entries, and a
finished-and-read chat is history, so neither is ever a stop. Landing on one of
this machine's chats opens it as a session (and its tab, if it has none); landing
on another machine's chat switches this TUI to that machine through the same path
as `enter` on the same rail row — including the environment switch and the
directory it adopts. Past the last entry it wraps to the first, so from a chat here
`ctrl+n` walks everything that needs you and comes back.

After a switch the list is the machine you landed on (its chats are now the first
group), which is exactly what the rail shows too: `ctrl+n` always numbers what you
can see, never a stale snapshot of the machine you left.

`ctrl+1` … `ctrl+9` number that same list and jump straight to it. A slot past the
end does nothing at all: the digits never wrap and never fall through to the
single-machine session tabs, because that is a different ordering. `<leader>1` …
`<leader>9` are untouched and still select a session tab, so the two numberings
stay separate keys.

With no other machine in the fleet the list is only this machine's chats, so
`ctrl+n` and `ctrl+1`…`ctrl+9` keep their previous meaning and nothing a
single-machine user relies on changes.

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
