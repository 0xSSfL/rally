# Using rally

[← README](../README.md)

rally behaves like opencode 2.2.5, so [opencode's documentation](https://opencode.ai/docs) applies too. This page
covers what's specific to rally.

- [Commands](#commands)
- [Where providers and models are configured](#where-providers-and-models-are-configured)
- [Usage](#usage)
- [Your other machines](#your-other-machines)
- [Sharing a project with another machine](#sharing-a-project-with-another-machine)
- [Reading another machine's chats](#reading-another-machines-chats)
- [Importing chats from another app](#importing-chats-from-another-app)
- [Notifications and sounds](#notifications-and-sounds)
- [The background service](#the-background-service)
- [Try it safely](#try-it-safely)
- [Environment variables](#environment-variables)
- [Certificates and proxies](#certificates-and-proxies)
- [Downloads on first use](#downloads-on-first-use)
- [Troubleshooting](#troubleshooting)

## Commands

| Command | What it does |
|---|---|
| `rally` | The TUI; starts the background server if it isn't running |
| `rally --standalone` | The TUI with a private server that exits with it |
| `rally run "prompt" -m provider/model` | One run without the TUI |
| `rally serve` | The HTTP API and web UI in the foreground |
| `rally auth login [--label NAME]` | Sign in to a provider, optionally naming this account (the TUI's `/connect` does the same) |
| `rally auth list` | List integrations and every stored account with its label, id and active marker |
| `rally auth switch <integration> [account]` | Choose the active account by label or id (picker when omitted) |
| `rally auth logout <integration> [account]` | Remove one account by label or id (picker when omitted) |
| `rally service status\|start\|stop\|restart` | Manage the background server |
| `rally pair --remote` | Remote access to this machine through OpenTunnel |
| `rally relay` | Run the Connect relay that your machines reach each other through |
| `rally connect setup\|devices\|share\|launch\|poll` | Sign a machine in to the relay, list peers, send a project, run a task |
| `rally connect chat <device>` | List another device's sessions, or read one session's messages |
| `rally usage [--json] [--since DAYS] [--provider ID]` | Recorded sessions, tokens, cost and known limits for every connected provider |
| `rally upgrade` | Install the latest release ([details](INSTALL.md#upgrading)) |
| `rally --help` | Every command and option |

**`rally run` reads extra prompt text from stdin** when stdin isn't a terminal, as upstream does. In scripts, pass
`</dev/null` if you have nothing to pipe in.

### Several accounts on one provider

One integration can hold any number of accounts. Each login adds a new row; `--label` names it, and labels must be
unique for that integration (without one, a name such as `100milionseek 2` is generated). Switching is per
integration, not per session: `auth switch` makes the chosen account the active one for every session using that
provider.

```sh
rally auth login 100milionseek --label personal
rally auth login 100milionseek --label work
rally auth list                       # 100milionseek  personal  (active)  stored  cred_...
rally auth switch 100milionseek work  # label or credential id; no argument opens the picker
rally auth logout 100milionseek personal
```

Logging out the active account promotes the newest remaining one; logging out the last one leaves the integration
unauthenticated. `auth export` / `auth import` carry all accounts, labels included.

## Where providers and models are configured

rally owns `~/.config/rally/rally.json` (or `rally.jsonc` in the same directory). It is the first place rally reads
providers and models from, and the only config file it writes to — the TUI's **Add a custom provider…** form saves
there, as do `rally mcp add --global`, `rally plugin` and the config API. The format is the upstream JSONC config
format, so an existing config can be copied in as-is:

```jsonc
// ~/.config/rally/rally.json
{
  "providers": {
    "my-endpoint": {
      "name": "My endpoint",
      "env": ["MY_API_KEY"],
      "package": "@opencode/ai/providers/openai-compatible",
      "settings": { "baseURL": "https://api.example.com/v1" },
      "models": { "my-model": { "name": "My model" } }
    }
  }
}
```

`opencode.json` / `opencode.jsonc` in the same directory, in project directories and inside `.opencode/` directories
are still read as **fallbacks**, so upstream-format configs keep working. rally never writes back to them; all edits
go to `rally.json`. As before, a project file outranks the global one and `.jsonc` outranks `.json` within a directory.

## Usage

`rally usage` shows one row per connected provider — every integration with a saved account — with its account
label(s), recorded sessions, tokens and cost, plus a `limit` column that is filled only where the provider really
reports a remaining allowance:

```text
rally usage · all time

PROVIDER           ACCOUNT                SESSIONS       TOKENS        COST  LIMIT
OpenCode Console   Acme                         12        1.2M       $12.34  $6.00 left
Anthropic          personal                      3      245.1k        $3.21  -
GitHub Copilot     work                          0            0        $0.00  -

12 sessions · 1.4M tokens · $15.55 recorded across all providers
```

Recorded usage is read from rally's own database, so it works offline and with no server running.
`--since N` limits the range to the last N days (default: all time), `--provider ID` filters one integration, and
`--json` prints the full report (per-provider and per-model totals, with quota details where known):

```sh
rally usage --since 7 --provider opencode
rally usage --json > usage.json
```

In the TUI, `/usage` (or `f4`) is a large analytics dashboard for all providers: a total figure and provider legend on
the left, a daily processed-tokens chart on the right, a totals strip (processed/cached/uncached tokens, output and
cache savings), a token-type bar, and a selectable `Model` / `Day` breakdown sorted by tokens or cost. The header
names the filters that are actually applied — `All providers / All accounts` until one is picked — and every figure
on the page (total, legend, chart, totals strip, token bar, breakdown) follows them. `p` cycles
`All providers → each provider → All`, `c` cycles the selected provider's account labels (a session row with no
credential belongs to no account and is left out while one is selected); changing the provider clears the account
because a label belongs to one provider. The header also switches between `Past 24h / 7 days / 30 days / 90 days`
and between the `Cost`, `Tokens` and `Limits` views; `1`–`4` pick the range, `tab` cycles the view, `d` flips the
breakdown, `↑↓` moves the selection, `enter` opens a model's details, `ctrl+r` refreshes, and `esc` closes. A model's
detail always shows its recorded tokens, sessions,
account and cost for the selected range; when the provider also reports a remaining allowance (OpenCode Console)
the limits follow underneath. The `Limits` view lists every connected provider: OpenCode
Console shows its real remaining workspace allowance/budgets, while providers that expose no quota show recorded
totals and "no quota reported by this provider". An unreachable provider simply has no limit — the dashboard
still loads.

## Provider router (automatic failover)

When one provider or account runs out — a rate limit, an exhausted quota, a bad key, an overloaded backend — rally
can move to the next one **inside the same turn** instead of failing. It is off by default; declare a chain in
`~/.config/rally/cli.json`:

```json
{
  "router": {
    "enabled": true,
    "chain": ["100milionseek/personal", "opencode/glm-5.3-flash-free"],
    "on": ["rate_limit", "quota", "auth", "overloaded"]
  }
}
```

- **Chain entries** are `provider/model`, or `provider/label/model` to pick a named account from
  [several accounts on one provider](#several-accounts-on-one-provider). They are tried in order.
- **`on`** lists what triggers a switch: `rate_limit` (429s and quota/credit exhaustion; `quota` is an alias),
  `auth`, `overloaded`, `unreachable`, `timeout`. If omitted, all of them apply. `other` can never be configured —
  a malformed request or a tool error must not hop providers, because that hides the bug.
- **Your own model is tried first.** The chain is a fallback, not an override, and each entry runs at most once
  per turn, so a broken chain cannot loop. If the whole chain fails you get the original error plus a note that it
  was tried.
- **You always see it happen.** A switch appears in the transcript as
  `Provider router switched from A to B because rate_limit`, and it is stored in the session history.
- **The conversation is kept.** The step re-runs on the new model with the same session, the same committed
  messages, the same agent and tools; only the model (and optionally the account) changes, and the retry budget
  resets so the fallback is not inheriting the broken provider's backoff.

A provider that reports a remaining allowance is shown in `/usage` → `Limits`, but the router itself is reactive:
it switches when a request actually fails. rally does not poll providers for remaining quota, because most of them
expose no such endpoint — a fabricated "you have 12% left" would be worse than none.

## Your other machines

The machine-centric model — what a machine is, the account-key rule, the
`rally serve` heartbeat, the fleet rail in the TUI — is documented in
[docs/ENVIRONMENTS.md](ENVIRONMENTS.md).

`~/.config/rally/machines.json` fills in how to reach each machine the relay
knows about:

```json
{ "machines": [
    { "name": "laptop",  "ssh": "laptop" },
    { "name": "scraper", "url": "http://10.0.0.4:4096", "password": "…" }
] }
```

### Machines on different GitHub accounts

The relay groups devices by account key. By default that key is the machine's `gh` user, so a server signed in as
one account and a laptop signed in as another end up in separate groups. Give them a shared key instead — any
string works, and one machine can join several groups:

```sh
# the scraping server
rally connect setup --relay http://relay:7788 --name scraping --account souhaib

# this machine, joining a shared key and its GitHub id
rally connect setup --relay http://relay:7788 --name laptop --account souhaib --account gh:81821313

# or comma separated in the environment
RALLY_CONNECT_ACCOUNT=souhaib,gh:81821313 rally connect setup --relay http://relay:7788 --name laptop
```

`rally connect devices` then lists both machines in one list. A machine registered in two groups is still one row
(the most recent `last_seen` wins), and `rally serve` heartbeats every group so all of its devices show online.

- **`ssh`** — rally runs `ssh -L` and starts `rally serve` on the far end; the tunnel and the remote server stop
  together. `rally` must be installed on that machine.
- **`url`** — rally connects to a `rally serve` already listening there.
- **Neither** — the machine still shows (it can run relay tasks) but cannot be entered.

A device counts as online while its `rally serve` is polling the relay (every 5 s, online window 15 s).

### Sharing a project with another machine

Files travel through the relay itself, sealed to the receiving device's key — no SSH, no open port, no shared
filesystem, and the relay only ever sees ciphertext:

```sh
rally connect share scraping                    # send the current directory
rally connect share scraping --path ~/Work/app  # or a specific one
rally connect share scraping --include-build    # include node_modules, target, ...
```

The receiving machine must be running `rally serve` (that is what accepts the transfer). It decides where the
project lands — under `<data>/rally/share/<project>`, i.e. `~/.local/share/rally/share/<project>` — so the sender
never needs to know its user name or home layout. The transfer is one-way: the sender streams and does not wait
for an acknowledgement, so nothing is lost if the same machine is also serving.

- `.gitignore` rules and build output (`node_modules`, `target`, `.venv`, `dist`, ...) are skipped, so what travels
  is what the project actually needs. `--include-build` overrides that.
- Each file is written as `<name>.rally-part` and renamed when whole, so an interrupted transfer never replaces a
  good file with a truncated one.
- Re-sending the same project reuses its folder, so "edit here, share, run there" updates one tree instead of
  piling up `app`, `app-1`, `app-2`. Files you deleted locally stay on the remote (nothing is removed for you).

### Reading another machine's chats

`rally connect chat` asks another device for its own session list or a session's messages. It goes through the
relay — **never SSH**, no `machines.json`, no open port — and the request and reply are sealed to the other
device's X25519 key, so the relay sees only ciphertext. Nothing is copied into your database; the answer is
rendered from the other machine's data.

```sh
rally connect devices                          # find the target's id or name
rally connect chat scraping                    # table of sessions (id, title, updated, cost)
rally connect chat scraping --limit 20         # more sessions (default: 50)
rally connect chat scraping --session ses_123  # that session's messages, oldest first
rally connect chat scraping --json             # raw JSON returned by the device
rally connect chat scraping --timeout 30       # wait longer for a reply (default: 20s)
```

The target device must be **online** — seen by the relay within 15 s — and **running `rally serve`**, because
that is the process that answers the request against its own database. If it is offline or not serving, the
command times out with a message saying so rather than hanging silently.

Both machines must see each other in the same relay group. By default the group key comes from `gh api user`,
so a server signed in as `SouhaibKarbous` and a laptop signed in as `0xSSfL` are in different groups. Join both
keys explicitly on the machine you run the command from (repeatable, or comma separated):

```sh
rally connect setup --relay http://relay:7788 --name laptop \
  --account gh:81821313 --account gh:312888897

# or:
RALLY_CONNECT_ACCOUNT=gh:81821313,gh:312888897 \
  rally connect setup --relay http://relay:7788 --name laptop
```

`rally connect devices` then lists both accounts' machines in one list. The public keys used to seal both
directions come from the relay's device list, never from a frame's claimed sender id.

If this machine runs the background service (`rally service status`), its own `rally serve` heartbeat polls the
same device queue and can ack the reply first. The command warns about this up front; if a request times out,
run `rally service stop` and try again.


## Importing chats from another app

`/import-app` in the TUI imports chat history that another coding app left on **the machine you are connected
to** — opencode's `opencode.db`, Codex's `~/.codex`, or Claude's transcripts. The import always runs on that
server, so after switching to another environment (`scraping`, say) the picker lists *that* machine's apps, its
paths and its counts, and the chats land in *its* rally database. Nothing crosses the network except the list and
the result: the import is one HTTP call to `GET /api/rally/import/sources` and one to `POST /api/rally/import`,
carried over the same relay-backed link as every other request.

```sh
rally session import-app                    # list the sources on this machine
rally session import-app opencode           # import from opencode into this machine's database
```

The CLI form is local by design: it reads this machine's history and writes this machine's database, so use it
when the terminal and the server are the same box. Importing into a machine whose rally predates these routes
(the picker answers `404`, or `501` when the route exists but no importer is registered) reports that the machine's
rally is too old and asks you to upgrade it — a remote environment needs a binary built with the importer before
`/import-app` can write into it. Re-running an import is safe: rows already present are counted as skipped, so
`0 imported` means everything was already there.


## Notifications and sounds

The TUI raises a desktop notification when a session needs you: a permission request, a question, a
finished turn, or an error. It is **on by default**; `/settings` → **Alerts** (or `cli.json`) changes it:

```json
{
  "attention": {
    "notifications": true,      // desktop notifications (default: true)
    "remote": true,             // also alert for chats on other machines (default: true)
    "sound": false,             // attention sounds (default: false, opt-in)
    "volume": 0.4               // 0..1, used by the sound players (default: 0.4)
  }
}
```

| Key | Default | What it does |
|---|---|---|
| `attention.notifications` | `true` | Raise a terminal desktop notification |
| `attention.remote` | `true` | Include the fleet's other machines (`tabs.fleet`), not only local sessions |
| `attention.sound` | `false` | Play a sound instead of staying silent |
| `attention.volume` | `0.4` | Volume for the sound players, `0`–`1` |

A notification is written to the terminal as **OSC 777** (`\e]777;notify;title;message\a`) plus **OSC 9**
(`\e]9;message\a`), which is what rxvt, foot, ghostty, WezTerm, iTerm2, kitty and most desktop terminals
understand. A terminal that understands neither shows nothing but is not harmed — one that also ignores OSC
silently drops the sequence. On Linux, GNOME Terminal and several others route these to the desktop
notification daemon; in a bare `screen`/`tmux` session the notification goes to the multiplexer's owner, which
may or may not forward it. `terminal-features` / `allow-passthrough` (tmux) or enabling OSC passthrough in
your emulator makes it arrive.

Notifications are suppressed while the terminal is **known** to be focused, so a window you are looking at
does not beep at you. Focus reporting (`CSI ?1004h`) is not universal: tmux only forwards it with
`set -g focus-events on`, and some emulators never send it. When rally has not been told anything it treats
the focus as *unknown* and notifies anyway, so a terminal without focus reporting still works.

Sound is deliberately **opt-in** and needs a player on `PATH`:

- macOS: `afplay`
- Linux: `paplay` (PulseAudio/PipeWire), then `ffplay`, then `aplay` — the first one found is used
- None found: rally falls back to the terminal bell (`\a`)

`attention.sounds.<kind>` (with `attention.sounds.default` as the fallback) points at a file for a specific
kind: `question`, `permission`, `error`, `done`, `subagent_done`. A subagent session never raises a desktop
notification; it shows up only in the rail and the transcript.

The whole feature is also a built-in plugin: `/plugins` → `opencode.notifications` turns it off for the
running TUI without touching the config file.

## The background service

The TUI starts a background server, which keeps running after you quit, as upstream's does. Later `rally` runs and
web UI tabs connect to it instantly.

- **Address:** port 18107 (28894 on Windows). rally does **not** use upstream's 49374 — a running opencode
  holds that port, and sharing it made rally fail to start.
- **Stop it:** `rally service stop`.
- **Never start it:** `rally service set disabled true`. Every `rally` then behaves like `--standalone`.
- **Restart it:** after copying a new binary in place, run `rally service restart`. The installer and `rally upgrade`
  restart it for you.

## Try it safely

`scripts/rally-sandbox` runs `target/release/rally` with its own config, data, state and cache folders under
`~/.local/share/rally-sandbox`. It never touches your opencode data:

```sh
scripts/rally-sandbox auth login
scripts/rally-sandbox --standalone
```

## Environment variables

Every upstream `OPENCODE_*` variable works as it does upstream. These are specific to rally:

| Variable | Purpose |
|---|---|
| `RALLY_BUN_PATH` (or `OPENCODE_BUN_PATH`) | Use this Bun binary for plugins and AI SDK packages instead of downloading one |
| `RALLY_BUN_MIRROR` | Download Bun from this mirror |
| `RALLY_PLUGIN_HOST_JS` | Use this plugin helper bundle instead of the embedded one |
| `RALLY_WEB_UI` | Serve the web UI from this archive or `dist` folder |
| `GITHUB_TOKEN` (or `GH_TOKEN`) | Sent to the GitHub API by `rally upgrade` and the update check, for a higher rate limit |

## Certificates and proxies

rally trusts the same certificates as upstream's runtime (Bun 1.4.4 with `--use-system-ca`), for HTTPS and
WebSockets:

| Source | Details |
|---|---|
| Mozilla root list | Built in |
| System store | The usual bundle files (such as `/etc/ssl/certs/ca-certificates.crt`) and certificate folders (such as `/etc/ssl/certs`). `SSL_CERT_FILE` replaces the bundle files; `SSL_CERT_DIR` (a `:`-separated list) replaces the folders |
| `NODE_EXTRA_CA_CERTS` | The PEM certificates in that file |

**Behind a TLS-inspecting proxy, or with a provider on a private certificate authority,** set
`NODE_EXTRA_CA_CERTS` to the authority's certificate file.

- **Unreadable file:** if that file can't be read or holds no certificate, the server prints
  `warn: ignoring extra certs from <file>, load failed: <reason>` and carries on without it, as upstream does.
  rally also writes the line to its log.
- **Turning checks off:** `NODE_TLS_REJECT_UNAUTHORIZED=0` turns certificate checks off.

**Proxies:** outgoing requests use `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY` and `NO_PROXY` (either case) with
upstream's rules. The OpenAI WebSocket transport also reads `WSS_PROXY` and `WS_PROXY`, and tunnels through `http:`
or `https:` proxies, with credentials taken from the proxy URL.

## Downloads on first use

When they're needed, rally downloads these into the opencode cache folder, the same way upstream does:

| Download | When |
|---|---|
| `ripgrep` | glob and grep, if `rg` isn't installed |
| Bun 1.4.4 | Plugins or AI SDK packages only (or set `RALLY_BUN_PATH`) |
| `opencode-pty` helper | Persistent terminals |
| npm packages | Plugins and AI SDK providers |

## Troubleshooting

Logs are in `~/.local/share/opencode/log/opencode.log`.

| Problem | What to do |
|---|---|
| A run ended before its tasks were done | `sh scripts/why-stopped.sh ses_…` shows, read-only, how the session's last runs ended: interrupted, model finished, or failed with a message |
| A process crashed | Every panic is logged as `panicked` with its message and source line: `grep panicked ~/.local/share/opencode/log/opencode.log` |
| The background service stopped | An open TUI starts it again by itself; `/restart` restarts it by hand. A stop by signal is logged as `server stopping signal=SIGTERM` (or SIGHUP, SIGINT); if that line is missing, it was killed with SIGKILL |
| The service dies when you log out of SSH | If `loginctl show-user "$USER" -p KillUserProcesses` says `yes`, run `loginctl enable-linger "$USER"` |
| The terminal is garbled after the TUI died | On a crash or a catchable signal, the TUI restores the terminal before exiting, like upstream. SIGKILL (for example from the out-of-memory killer) can't be caught: type `reset` and press Enter |
| `rally` still runs an old version after an upgrade | `command -v rally` shows which copy runs; remove the older one from your `PATH` |
