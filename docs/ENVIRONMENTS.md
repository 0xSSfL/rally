# ENVIRONMENTS — machines, the relay and the fleet

rally connects every machine you own into one list: a laptop, a server, a
CI box. This page is the machine-centric model — what a machine is, what the
relay does, how the groups work, and the environment rail and picker in the TUI.
`docs/FLEET.md` is the deeper design doc (wire contract, phases).

## The one rule that decides whether two machines see each other

**Groups are the anchor, not devices.** The relay lists the devices that
signed in to the same account key. Machines that signed in to different
`gh` accounts land in different groups and never see each other. Give every
machine the same key — see [the group model](#the-account-group-model).

## What a machine is

A machine is a computer you connect through the relay. `rally connect setup`
runs on each machine:

```sh
rally connect setup --relay http://<relay-host>:7788 --name scraping
```

Output:

```
signed in as souhaib,
accounts: souhaib
device: scraping (scraping-1a2b3c4d)
relay: http://<relay-host>:7788
agents: opencode, claude
config: ~/.config/rally/connect.json
```

`~/.config/rally/connect.json` (mode 0600) holds everything the machine needs:

- `relay` — the relay URL it signs in to.
- `account` — the account key (see below).
- `device` — `{ id, name, public_key, harnesses, last_seen }`:
  - `id`: the device id, `<HOSTNAME>-<8 hex chars>` (the host is `$HOSTNAME`,
    or `host` when unset; the nonce is random per setup).
  - `name`: the `--name` you passed.
  - `public_key`: the machine's X25519 identity key, public half.
  - `harnesses`: the agent CLIs `rally` found on the machine with `which` —
    `opencode`, `codex`, `claude` and `rally` — what other machines can run
    there. `local_harnesses()` in `crates/rally/src/commands/connect.rs`.
  - `last_seen`: when the relay last saw it (epoch millis).
- `secret` — the X25519 secret half (never sent to the relay).
- `token` — this machine's relay auth token.
- `extra` — the other account groups this machine joined (see below).

One machine is one device: joining several groups keeps the same id and
keypair, so it appears once even in multi-group setups.

Providers and models are **not** stored in `connect.json`: each machine keeps its own
`~/.config/rally/rally.json`, which rally reads first and writes to. An `opencode.json[c]` file is
only a read-only fallback there. Copy the `providers` block to another machine if it should use the
same endpoints — see [Where providers and models are configured](USAGE.md#where-providers-and-models-are-configured).

## The relay

One process, hosted somewhere always reachable by every machine. The relay
answers `GET /` with 404 (it serves `/v1/*`); everything it carries is
sealed to the recipient's public key, so it sees ciphertext, not content.

```sh
# on the always-on machine
rally relay --hostname 0.0.0.0 --port 7788
```

Verify it answers:

```sh
curl -s -o /dev/null -w '%{http_code}\n' http://<relay-host>:7788/
# 404 is the expected answer
```

## The account-group model

- **Default:** the machine's `gh` identity, `gh:<id>` where `<id>` is the
  numeric id from `gh api user`. Two machines signed in as different GitHub
  accounts land in different groups.
- **Shared key:** give every machine the same `--account` key (repeat the
  flag to join several groups). Any string works — your example uses
  `souhaib`. So: the server (`SouhaibKarbous`) gets
  `rally connect setup --relay http://<relay-host>:7788 --name scraping --account souhaib`,
  and the laptop gets the same `--account souhaib`. The default without the
  flag would put the two machines in different groups.
- **Alternative:** `RALLY_CONNECT_ACCOUNT=souhaib rally connect setup ...`
  (comma-separated when joining several).
- A machine registered in two groups is still one row: `rally connect
  devices` shows one entry, with the most recent `last_seen`.
- `rally serve` heartbeats every group of the machine, so all of its devices
  show online.

## Online status and the heartbeat

`rally serve` is what keeps the machine visible. It polls the relay every 300
milliseconds (`crates/rally-connect/src/presence.rs`). The poll is a cheap peek
and also serves chat requests and tunnelled HTTP requests, so the short cadence
is what makes `enter` on a remote environment responsive. A machine counts as
online when the relay has seen it within `ONLINE_WINDOW_MS = 15_000` —
"online" means "its `rally serve` is alive and talking to the relay", not a ping.

The heartbeat reads `connect.json` **once, at `rally serve` boot**. If you
ran `rally connect setup` while an old `rally serve` is up, restart it:

```sh
rally service restart      # or: rally serve in the foreground
```

Everything that reads the relay live (`rally connect devices`, the environment
picker) does not need the restart — only the heartbeat does.

Verify the fleet:

```sh
rally connect devices
```

Online-first, then by name; `*` marks this machine's own devices.

## The environment rail and picker (TUI)

The **left rail is always on** and shows the environment you are connected to
first, then every other machine from the fleet snapshot with its agents' **active**
chats beneath it. So while you work on your local machine you can still see the
other machines' agents and chats at a glance. The first header names where you
are (the machine's name after a switch, or "this machine" locally); every other
machine gets its own header and its active agent chats. A chat is active when a
turn is running, an approval or a question waits, it finished and has not been
read, or it is a local chat open in a tab here — a finished-and-read chat is
history and is not drawn. Each chat carries a status dot — `!` waiting for an
approval, `?` waiting for an answer, the busy spinner while a turn runs, `✗` a
failed chat, `•` a finished one, `·` idle — and shows its title, with its model
and cost (`deepseek-v4.1-flash-free · $0.42`) on a muted line of its own beneath
the title. There is no `+ New session` row — start new chats with `ctrl+x n`
(`session.new`) or the command palette.

**`ctrl+x e` opens the centered environment picker**, the switching surface.
Enable the machine source
in `~/.config/rally/cli.json`:

```json
{ "tabs": { "layout": "vertical", "fleet": true } }
```

It is independent of the tab layout; the **rail** needs a wide-enough terminal —
at least 74 columns, the rail's preferred 30 beside 44 of content
(`crates/rally-tui/src/app/fleet.rs`, `fleet_rail()`). Below that the rail stays
hidden. The `ctrl+x e` picker is a centered modal and is **not** width-gated:
it works in any window size, exactly like `ctrl+p`.

The rail is not a fixed 30 columns: it fits the longest line it draws (machine
names, headings, chat titles, model sublines), with a floor of 22 columns and a
ceiling of 72 or the terminal minus 44, so the transcript always keeps a readable
minimum. Dragging its right edge stores a width of your own and stops the fitting;
double-clicking the edge returns to it. The choice is remembered in the `layout`
keyed store with `verticalTabsWidth`.

`ctrl+x e` (`fleet.focus`) opens a centered **Select environment** dialog. One
row per machine: the connected environment first, then every machine in the
fleet snapshot, each showing its status (`current`, `online`, `offline`, or the
error reason such as `too old`) and its chat count — the machine's real total
with the active figure beside it (`online · 12 chats · 3 active`), so the number
reconciles with the shorter rail. A machine that cannot be reached keeps its own
row with the reason beside it — a failing machine never blanks the rest.

- `↑`/`↓` or `j`/`k` move the selection.
- `enter` switches the whole app to that machine's environment — the session
  pane reconnects to it, and the rail's header becomes that machine's name.
  Activating the current row simply closes the picker. Machines whose entry
  declares only an `ssh` host cannot be switched to yet: switching falls back to
  the read-only summary dialog.
- `esc` (or `ctrl+c`) dismisses the picker without switching.
- `ctrl+x shift+e` (`fleet.refresh`): refresh the fleet immediately.

`enter` on a chat in the rail itself opens it when it is local; on another
machine's chat it switches to that machine through the same path as the picker.
The picker remains the dedicated switching surface.

A switch replaces the data as well as the endpoint: sessions, tabs, transcripts
and per-session view state from the machine you left are dropped, then the new
machine's session list is fetched (`Client::session_list`, following cursors so
a large fleet is not cut at the server's default page size) into the store.

A switch also remembers **the workspace you left and restores the one you enter**
(`App::save_workspace` / `App::restore_workspace`). Each environment has its own
workspace — open tabs in order, the open chat, per-tab scroll position, prompt
drafts, the rail's cursor and scroll — so `scraping`'s tabs and drafts never mix
with this machine's. The workspace is **local UI state**: it is written to
`<state>/<channel>/tui/environments.json` (the same keyed store `layout` lives in,
under `rally`'s own state directory) on the machine running the TUI, keyed by the
machine's relay device id (`fleet.snapshot.machines[].id`), with the fixed key
`local` for this machine and for a plain `--server`. It is never sent to a peer
and never written into another machine's storage.

The server stays the authority: after the target's session list is adopted, a
tab or open chat whose session the server did not report is dropped silently
(debug log, no toast), so a chat deleted on that machine cannot be reopened and a
session id from one environment can never open in another. An environment with
nothing saved behaves exactly as before — cleared, then adopted. User
preferences (models, pins, prompt history, keybinds, config, theme) are global
and survive every switch.

A switch also replaces the **directory**: the launch directory belongs to the
machine running the TUI, and sending it to a peer that does not have it makes
`ctrl+x l`, a new chat and the catalogs answer `404 LocationNotFoundError`. The
app therefore adopts a path the target reported — the folder the environment was
last working in when the peer still has a chat there, else the folder of the chat
being entered, else of its newest chat (`App::switch_directory`) — and re-reads
the location and catalogs there. A machine with no chats is asked for its own
default location (`Client::location_default`, no directory parameter). Switching
back to this machine puts its launch directory back, since the peer's path
adopted on the way out means nothing here. As a
last resort, if a scoped location lookup still fails, `ctrl+x l` lists every
project on that machine instead of showing "Could not load sessions.". The
rail's `agents` section and `ctrl+x l` therefore show the machine you switched
to, and no stale session id can be opened. The relay still lists your own device
as a remote entry after the switch; the rail skips the environment row matching
the connected machine (by device id, falling back to its name) so it gets
exactly one row.

### The rail has two sections

The left rail separates *where you can be* from *what you can open*, in that
order:

```
 environments ───────────────
 ● this machine            ●  the environment this TUI is connected to
 ▾ scraping                ▾  another machine, `enter` switches to it
 agents ─────────────────────
   this machine               active chats of the connected environment
   · TUI                      (the model line sits under each title)
     claude-sonnet · $0.12
   scraping                   active chats of each other machine
   ✗ 13-provider …
   • Fix the Reswip Deploy
```

Only *active* chats are listed: a turn running, something waiting on you, a finish you
have not read, or a local chat open in a tab. A machine with none gets no header under
`agents`, and if no machine has any, the `agents` heading is omitted and only the
`environments` list remains.

Arrow keys move through environments *and* chats (headings and the model sublines are
never selectable), so an environment is switched to directly with `enter` — no round
trip through `ctrl+x e` needed — while `enter` on a chat opens it (this machine)
or switches to that machine. `ctrl+x e` still opens the centered picker.


`~/.config/rally/machines.json` is optional: an `ssh` host (rally runs `ssh -L`
and starts `rally serve` there) or a `url` (a `rally serve` already listening
there, basic-auth password optional). `url` wins when both are set.

### How `enter` reaches a remote machine

The machine table is only an override. When a device has **no** `machines.json`
entry (the normal case — `rally connect setup` does not write one), switching
uses a **relay-backed HTTP bridge**, so no `ssh -L` and no inbound port on the
remote machine are needed:

1. The TUI asks the `rally` binary (`switch_env_hook()` in
   `crates/rally/src/commands/mod.rs`) to resolve the device.
2. `rally_connect::http::start()` binds a loopback listener on
   `127.0.0.1:<ephemeral>` and keeps it alive for the life of the TUI (one per
   device id). The TUI's API client is pointed at that ordinary `http://` URL —
   it needs no changes.
3. Each HTTP request to the proxy becomes a `ChatOp::Http` frame (method, path,
   query, headers, base64 body), sealed to the target device's X25519 key and
   pushed to the relay. The relay sees only ciphertext.
4. The target's `rally serve` heartbeat decrypts the frame and calls its **own**
   local server (`127.0.0.1:<service port>`) with the password from its service
   registration/config. It seals the HTTP response back as a `chat.response`.
5. The proxy correlates the reply by request id and replays it to the TUI.

**The machine you leave stays a switch target.** Each `chat.fleet` request asks
every device on the account, including this one, and the answer carries the
requester's own id as `local_id`. `Fleet::is_current_env()` uses it to keep the
connected environment out of the rail's second level and out of the picker's
duplicate row, while leaving every *other* machine — including the one the TUI
was started on — selectable. So `ctrl+x e` → `enter` on another machine, then
`ctrl+x e` → `enter` on the machine you came from, is a round trip: nothing is
stranded. Switching back to the machine rally was started on goes straight to
its local `service.json` endpoint rather than through the relay proxy.

Every request and response is bounded (4 MiB per body). Only devices in the same
relay account group can talk to each other, and the relay never learns the
password or the content.

**Limitations (verify on real hardware):** responses are buffered into a single
frame, so there is no true streaming. `GET /api/event` (SSE) is delivered in
short batches and the TUI reconnects between them — events emitted between
batches can be lost, and the first batch must fit inside the TUI's 2 s SSE
connect timeout. The PTY WebSocket path is not tunnelled by this bridge. Normal
API calls (session list, transcripts, prompts, permission answers, filesystem)
work request/response through the relay.

## Known issues

1. **`harnesses` reports `none` when `rally serve` runs without `~/.local/bin`
   in its PATH.** Non-interactive SSH starts shells without the login PATH,
   so `which claude` (and `opencode`, `codex`) resolve nothing and
   `local_harnesses()` reports `none`. Fix: start `rally serve` through a
   login shell (`bash -l -s`-style) or export a PATH that includes
   `~/.local/bin` first.
2. **Re-running `rally connect setup` mints a NEW device.** The id contains a
   random nonce (`<HOSTNAME>-<8 hex>`), so the machine shows up again in the
   picker as a duplicate. There is no unregister command — expect the duplicate
   rows.
3. **`scp` silently truncates the rally binary when you copy it to a machine
   for its `rally serve`.** The binary is ~82 MB. Use
   `gzip -1 | ssh <host> 'cat > rally'` (or `rsync`) instead of scp.

## Troubleshooting

| Symptom | What to check |
|---|---|
| Machine shows `offline` | The relay has not seen it in 15 s. Run `rally connect devices` on any machine of the group, then `rally serve` on the machine itself: it must be running and have been started after `rally connect setup` (the heartbeat reads `connect.json` once at boot). |
| `enter` does nothing on a remote row of the picker | The device is offline (its `rally serve` is not polling the relay) or it has no `connect.json` on this machine — run `rally connect setup`. If a `machines.json` entry exists with only `ssh`, there is no tunnel helper: remove that entry to use the relay bridge, or add a `url`. |
| Remote TUI connects but never gets live updates | SSE is replayed in batches, not streamed (see [How `enter` reaches a remote machine](#how-enter-reaches-a-remote-machine)). Refresh to pick up new state. |
| A machine is missing from `rally connect devices` | Wrong group: the machine's `account` key differs from yours. Check both machines' `connect.json` (`account` field). |
