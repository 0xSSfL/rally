# Using rally

[← README](../README.md)

rally behaves like upstream 2.2.5, so [upstream's documentation](https://opencode.ai/docs) applies too. This page
covers what's specific to rally.

- [Commands](#commands)
- [Where providers and models are configured](#where-providers-and-models-are-configured)
- [Usage](#usage)
- [Your other machines](#your-other-machines)
- [Sharing a project with another machine](#sharing-a-project-with-another-machine)
- [Reading another machine's chats](#reading-another-machines-chats)
- [Functions: always on](#functions-always-on)
- [Voice dictation](#voice-dictation)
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
| `rally voice status\|list\|download\|select\|remove\|transcribe` | Voice dictation (on by default) and its local speech models; downloads ask first, showing size and RAM |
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

### One compatibility knob rally adds: `maxImages`

A session replays its whole history every turn, so a provider that enforces a hard per-request image limit answers
`400 too_many_images` ("At most 8 images per request") on *every* turn once the transcript holds more screenshots
than it allows — the session wedges permanently. rally bounds the images one request carries: the oldest are
replaced with `[image omitted: <file>]` (named, so the model knows what it lost and can read it again) and the
newest are kept.

A model that declares nothing gets the conservative default, `8` (`DEFAULT_MAX_IMAGES` in
`crates/rally-ai/src/images.rs` — the strictest limit seen in the wild). Raise it for a provider that allows more:

```jsonc
// ~/.config/rally/rally.json
{
  "providers": {
    "my-endpoint": {
      "models": {
        "my-vision-model": { "compatibility": { "maxImages": 32 } }
      }
    }
  }
}
```

`maxImages` may be set on a provider's `compatibility` too, where its models inherit it. `0` elides every image.
`/compact` also clears a wedged session, since it summarises the images away — but the cap is what stops the wedge
from happening at all. This is a deliberate difference from upstream, which has no such bound
([details](COMPATIBILITY.md)).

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
moves to the next model or account **inside the same turn** instead of failing, and remembers the failure so the
*next* turn skips it too. It is **on by default**: an absent `router` block is an active router, and with no chain
written the policy tier ranks every available model in your catalog as a candidate.

To turn it off, write this in `~/.config/rally/cli.json`:

```json
{ "router": { "enabled": false } }
```

You do not have to hand-edit JSON for it: `/settings` → **Router** has **Automatic failover** (`router.enabled`),
**Switch order** (`router.policy`), **Rotate accounts** (`router.rotate_accounts`), exclusive-chain, known-free-only
and reset-queue toggles; `on`, `chain`, allowed providers, cost cap and cooldowns stay in `cli.json`. An empty `on` list also disables the router, since then
no failure triggers a switch.

Everything else is optional tuning. The block below shows every key, and each one can be left out:

```jsonc
// ~/.config/rally/cli.json
{
  "router": {
    "enabled": true,                                       // redundant: on is the default
    "chain": ["opencode/glm-5.3-flash-free", "openrouter/some-free-model"],
    "on": ["rate_limit", "quota", "auth", "overloaded"],
    "policy": "free_first",
    "exclusive_chain": true,
    "allowed_providers": ["opencode", "openrouter"],
    "free_only": true,
    "max_cost_per_million": 0,
    "wait_for_reset": true,
    "max_wait_ms": 900000,
    "cooldown_ms": 60000,
    "max_cooldown_ms": 900000
  }
}
```

- **Chain entries** are `provider/model`, or `provider/label/model` to pick a named account from
  [several accounts on one provider](#several-accounts-on-one-provider). They are tried in order, the whole chain
  ahead of the ranking; within the chain, an entry the health registry still has cooling down moves behind the chain
  entries that are available. The account and model parts may each be `*`: `100milionseek/*/glm-5.3-flash-free` is
  "this model on every account of that provider", `100milionseek/*/*` is "that provider's best model on every
  account", and `opencode/*` is "whichever model that provider ranks best under `policy`".
- **With no chain, `policy` ranks the whole catalog.** Every enabled chat model on an available provider is a
  candidate — the same model on another provider ahead of the rest under the default — so multi-provider failover
  needs no chain at all. Writing `policy` only changes that order.
- **"Available" includes rally's own free models.** The tier ranks every model rally can reach, and that includes the
  free Zen models rally ships: they are enabled even while you are signed out and even when the project declares
  no `opencode` provider, so a switch can land on a model you never configured. That is usually free capacity, but it
  is outside your own provider list under the open policy tier. A non-empty `chain` is an exclusive approved
  boundary by default (`exclusive_chain: true`); set it false only to explicitly allow rotation/policy candidates
  after the chain. `allowed_providers` additionally restricts every tier to named providers/integrations.
- **`on`** lists what triggers a switch: `rate_limit` (429s and quota/credit exhaustion; `quota` is an alias),
  `auth`, `overloaded`, `unreachable`, `timeout` (spelling aliases such as `network` for `unreachable` are accepted).
  If omitted, all of them apply. `other` can never be configured — a malformed request or a tool error must not hop
  providers, because that hides the bug.
- **`policy`** is `same_model_first` by default: other providers' models with the same id come first (a like-for-like
  swap), then everything else in catalog order (newest release first). `free_first` selects only models with complete
  known zero pricing; paid and unknown-pricing models are excluded. `cheapest` orders known input + output + cache
  price first and unknown pricing last. An invalid router block (unknown key/policy/reason, bad chain entry, or
  invalid boundary value) fails closed: failover, rotation, scheduler and reset-wait stay off until it is fixed,
  and the problem is reported in the transcript.
- **Spending boundary.** `free_only: true` applies the known-zero rule under every policy. `max_cost_per_million`
  rejects candidates above the cap and every candidate whose pricing is unknown.
- **Reset queue.** When no approved fallback is available after a quota/free-limit failure, `wait_for_reset`
  (default on, `max_wait_ms` default 15 minutes total per turn; longer resets surface immediately with their retry time) queues the same step until a known
  provider-declared/recorded reset (or an approved fallback's earlier reset), publishes the retry countdown,
  then auto-continues. Unknown reset times are not invented. It never rotates IPs to bypass a limit; account
  rotation/scheduling remain separate explicit opt-ins for legitimately owned credentials and stay inside the
  configured boundary.
- **Scope.** The boundary governs fallback/scheduler movement. The model you explicitly selected for the turn
  is your choice and is not silently replaced or blocked by fallback pricing rules; configure an exclusive
  chain/allowlist/free-only/cap to bound where failover may go. With no boundary configured, the open policy
  tier can still fail over to any available provider.
- **`rotate_accounts: true`** tries the same model on the *same provider's* other credential labels — the fix when
  one key on a provider is exhausted and the others are not. Without it a second key on that provider is only used
  when a `chain` entry names it (`provider/label/model`, or a `provider/*/model` wildcard), because the policy tier
  always sends the provider's selected credential. Providers that each hold a single key are handled by `policy`
  instead, by picking a different provider. Rotation runs before the policy tier.
- **Your own model is tried first.** The chain and the ranking are a fallback, not an override, and each candidate
  runs at most once per turn except a candidate whose known reset elapsed during a reset wait, so a broken chain cannot loop. The one exception is a model the health registry already
  knows is cooling down: the turn moves off it before sending (see below) instead of paying for the failure again.
- **If everything fails** you get the original error with a note that the fallback list was tried, e.g.
  `… (provider router tried all 3 fallback entries for rate_limit)`: the number is the longer of your `chain` and the
  candidates actually walked. **If there was nothing to fail over to** — nothing but the failing model was tried this
  turn — you get the plain original error and rally's normal retry/failure path, with no router note claiming that an
  empty list was exhausted.
- **`cooldown_ms` / `max_cooldown_ms`** (60000 and 900000 by default) control how long a failed model is skipped: the
  base doubles on each consecutive failure, up to the cap. A provider's own `Retry-After` wins when it sends a sane
  one, and is clamped to the cap so a hostile or bogus header cannot park an account for years.
- **You always see it happen.** A switch appears in the transcript as
  `` Provider router switched from a/m1 to b/m2 because `rate_limit` (provider.rate-limit). ``, and it is stored in
  the session history.
- **The conversation is kept.** The step re-runs on the new model with the same session, the same committed
  messages, the same agent and tools; only the model (and optionally the account) changes, and the retry budget
  resets so the fallback is not inheriting the broken provider's backoff.

### Many providers, one key each

The common shape — several providers, each with a single key, most of them serving the same model — needs no
configuration at all. The default `same_model_first` policy already ranks the same model id on every other provider
ahead of anything else, so a 429 on one provider moves the turn to the same model elsewhere. If you want to see the
key spelled out, this is the whole config that shape needs:

```json
{
  "router": {
    "policy": "same_model_first"
  }
}
```

`"free_first"` uses only known-free capacity and `"cheapest"` goes for the lowest known input + output + cache price;
both reorder candidates *across* providers, which is exactly what this tier is for. No `chain` is needed for any of
them — a chain pins specific `provider/model` pairs in a specific order, it is not what makes failover work.

`rotate_accounts` does not help this shape: it rotates credential labels inside one provider, so a provider with
exactly one key contributes exactly one candidate. Several single-key providers are the policy tier's job.

### The health registry (why the next turn is smarter)

Each switchable failure of the model in use — rate limit, exhausted quota, bad key, overload, transport error,
timeout — is recorded in `~/.local/state/rally/health.json`, keyed by *provider, account label and model*, so
`100milionseek/personal` and `100milionseek/work` fail and recover independently. The file is shared by every session
on the machine: a key that is cooling down is skipped by all of them, not just the one that hit the limit. It is the
router's memory, so a disabled router writes nothing new to it; `/health` then shows only what was recorded before.

That is what makes turn two different from turn one. Before a turn spends a request, the router checks the registry
for the model it is about to use and switches first if that model is still cooling down — so a known-dead account
costs no wasted 429. A step that succeeds clears the cooldown and the failure count for the model that answered, so
the registry reflects what is actually broken rather than what once was.

Failure sources are deliberately passive: the outcome of the last real request, plus a provider's real quota
endpoint where one exists (OpenCode Console, shown in `/usage` → `Limits`). rally does not poll providers for
remaining quota, because most expose no such endpoint — a fabricated "you have 12% left" would be worse than none.

### Inspecting it

`/health` in the TUI lists every recorded model, grouped by provider and with an account column, showing its state
(`ok`, `rate_limited`, `quota_exhausted`, `auth_failed`, `overloaded`, `unreachable`), how long its cooldown has left
under `retry`, the failure count and the last error kind behind it, with a header counting
`N available · M cooling down`. It reads the same file the router writes, so what you see is what the next turn will
act on. On a remote session the panel reports `unknown (remote)` rather than showing this machine's state.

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
# the buildbox server
rally connect setup --relay http://relay:7788 --name buildbox --account personal

# this machine, joining a shared key and its GitHub id
rally connect setup --relay http://relay:7788 --name laptop --account personal --account gh:81821313

# or comma separated in the environment
RALLY_CONNECT_ACCOUNT=personal,gh:81821313 rally connect setup --relay http://relay:7788 --name laptop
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
rally connect share buildbox                    # send the current directory
rally connect share buildbox --path ~/Work/app  # or a specific one
rally connect share buildbox --include-build    # include node_modules, target, ...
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
rally connect chat buildbox                    # table of sessions (id, title, updated, cost)
rally connect chat buildbox --limit 20         # more sessions (default: 50)
rally connect chat buildbox --session ses_123  # that session's messages, oldest first
rally connect chat buildbox --json             # raw JSON returned by the device
rally connect chat buildbox --timeout 30       # wait longer for a reply (default: 20s)
```

The target device must be **online** — seen by the relay within 15 s — and **running `rally serve`**, because
that is the process that answers the request against its own database. If it is offline or not serving, the
command times out with a message saying so rather than hanging silently.

Both machines must see each other in the same relay group. By default the group key comes from `gh api user`,
so a server signed in as `example-account` and a laptop signed in as `0xSSfL` are in different groups. Join both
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

### Driving a chat on another machine with your own provider key

When the fleet rail switches the TUI to a peer (`ctrl+x e`), the peer runs the turn — so it resolves the model
against **its own** providers. A chat on `buildbox` could only use the models `buildbox` happens to hold a key
for, even if you picked a model whose key is on your laptop.

`chat.turn` closes that gap: the machine driving the turn sends the credential for the provider it selected,
and the peer uses it **in memory, for the turns that machine drives** — never written to disk, never merged
into its config, and visible only to that one session's next turn, not to this machine's other chats. The
offer is consumed by whichever turn resolves that session first, so a prompt this machine's own user sends on
that chat inside the window can take it, and the driver's key is spent on a turn the driver did not make.

A provider the peer does not have at all travels too. When the selected provider is one this machine
defines and the peer does not, its whole definition — base URL, package, models, settings — goes with the
turn and is used for that turn only, on top of the peer's own catalog. It is never written to the peer's
config and never reaches the peer's other chats.

The model you picked travels as well, and always — even when the provider needs no key or definition,
because the peer may already hold it. A remote chat's model choice is kept on your machine rather than in the
peer's session row, so that row holds whatever that machine last ran; the offer is what makes it run your pick
instead. If the peer cannot resolve the model you picked, the turn is refused as *Model unavailable* rather
than quietly running the model it does have — a substitution would look like it worked and be the wrong answer
to the wrong question.

Three definitions are deliberately **not** carried, and the command says why rather than failing quietly:

- one that authenticates with `env` — its key is what travels, not the definition;
- one with `canonical` — that resolves to the identity the peer signs in with, which a driver cannot
  substitute;
- one whose endpoint is loopback (`localhost`, `127.0.0.1`, `::1`, `0.0.0.0`) — loopback means "this
  machine", so carrying a local runtime like `ollama` would make the peer call itself.


The peer's config decides whether to accept it:

```jsonc
{
  "fleet": {
    "accept_turn_config": true,             // default: false — a machine has to opt in
    "trusted_devices": ["dev_abc123"]       // default: unset = any device in the same relay group
  }
}
```

It is off by default because taking a secret from a peer is an operator decision, not something an account
relationship should grant. `trusted_devices` narrows it to named relay device ids (`rally connect devices`);
leaving it unset trusts every device in your relay group, which is the same boundary the fleet rail already
uses. An explicit empty list trusts nobody — write the id you mean.

You do not have to edit that JSON by hand. On the machine that will accept the key:

```bash
rally connect config list                 # what this machine currently accepts
rally connect config grant dev_abc123     # trust that device, and turn acceptance on
rally connect config revoke dev_abc123    # stop trusting it
```

`grant` also sets `accept_turn_config: true`, because granting trust while the feature is off would do nothing
and look like it had. `revoke` never deletes the key: revoking the last device leaves `"trusted_devices": []`,
which trusts nobody, and the command says so — deleting the key instead would quietly widen trust back to the
whole relay group. All three commands edit this machine's own `rally.json` (or `rally.jsonc`, if that is the
file present) and keep the rest of the document, comments included. There is no remote form: run them on the
machine whose trust you are changing.

It is a convenience filter, not a security boundary. The relay does not authenticate who posts a frame, so a
device id is a claim rather than a verified identity: `frame.from` is not checked against the poster, and naming
an id here does not prove that device is the one asking. Treat it as a guard against the wrong device by
accident, not against a hostile relay.

Three limits worth knowing:

- The peer must hold the provider, or this machine must define it well enough to send. A provider the peer
  lacks resolves from the carried definition — unless it is `env`, `canonical` or loopback, which are
  refused on purpose (above). A bare key with no definition and no peer-side provider changes nothing.
- It applies to the turn, not the session. The next prompt that peer runs from its own machine resolves
  against its own config again, which is why nothing has to be revoked afterwards.
- A subagent started by a driven turn does not inherit the key. A subagent runs under its own session id, so
  the offer does not reach it: it resolves against the peer's own store, which either has no key for that
  provider and fails the request or bills the peer for the work.

Nothing on the wire depends on the brand: `rally connect chat` itself does not send a credential, because it
only reads another machine's history.


## Functions: always on

Working Rally functions are always active by default — there is no
Features/Functions settings page and no activate/deactivate toggles. That includes the todo list, the **scheduler/automations**
(available in every project; creating an automation is still your action),
artifacts, media blobs, Console watches, MCP events and skills, image
generation, the Linux bubblewrap **sandbox** for agent shells, voice
dictation, and notifications/sounds.

Advanced-config opt-out only, per function: `"features": { "<key>": false }` in
`rally.json`, or `RALLY_FLAGS=-<key>` in the environment (comma-separate
several). The legacy `experimental.<key>` spelling is still read as an alias
below the new key.

> [!WARNING]
> The sandbox needs **bubblewrap** (`bwrap`). If it is missing, rally warns
> loudly that agent shells are not jailed instead of silently pretending —
> install bubblewrap, set `"features": { "sandbox": true }` to refuse
> unsandboxed commands instead of falling back, or opt out with
> `"features": { "sandbox": false }`.
> Network hosts from inside the jail still need your allowlist approval.

Not on by default, deliberately: `video_generate` and `full_codemode`
(unfinished, no shipped consumer), `subagent_claim_enforce` (safety: a hard
write failure mid-rewrite is worse than the warning), peer secret acceptance (explicit grant only —
silence is not consent), provider warming (spends quota; explicit or
budget-capped), and text-to-speech/live voice (not built yet; dictation
below is the shipped voice feature).

## Voice dictation

Dictation is **on by default**: press `Ctrl+D` in the TUI prompt (the footer
shows the mic key while idle), speak, and the transcript lands in your draft
for review. No enable flag; opt out with `"voice": { "enabled": false }` or
the Dictation row in `/voice` (Settings). `rally voice status` shows the
state from a terminal.

The one explicit step is the speech model: rally never downloads one
automatically. With no model installed, dictation and `rally voice status`
say so and point at the install route — `/voice` in the TUI (Settings) or:

```sh
rally voice list            # models, download sizes and RAM estimates
rally voice download base   # asks first, showing size + RAM; --yes confirms
rally voice select base
```

Transcription runs locally with the native engine; audio is not uploaded
for transcription. Text-to-speech and live voice conversation are not built
yet and will default on when they land.

## Notifications and sounds

The TUI raises a desktop notification when a session needs you: a permission request, a question, a
finished turn, or an error. It is **on by default**; `/settings` → **Alerts** (or `cli.json`) changes it:

```json
{
  "attention": {
    "notifications": true,      // desktop notifications (default: true)
    "remote": true,             // also alert for chats on other machines (default: true)
    "viewing": "notify",        // "notify" alerts even while viewing the chat; "silent" withholds (default: "notify")
    "sound": true,              // attention sounds (default: true)
    "volume": 0.4               // 0..1, used by the sound players (default: 0.4)
  }
}
```

| Key | Default | What it does |
|---|---|---|
| `attention.notifications` | `true` | Raise a terminal desktop notification (independent of `attention.sound`) |
| `attention.remote` | `true` | Include the fleet's other machines (`tabs.fleet`), not only local sessions |
| `attention.viewing` | `"notify"` | `"silent"` withholds the alert only when the terminal is focused **and** showing the chat that finished |
| `attention.sound` | `true` | Play a sound; set `false` to stay silent |
| `attention.volume` | `0.4` | Volume for the sound players, `0`–`1` |

A notification is written to the terminal as **OSC 777** (`\e]777;notify;title;message\a`) plus **OSC 9**
(`\e]9;message\a`), which is what rxvt, foot, ghostty, WezTerm, iTerm2, kitty and most desktop terminals
understand. A terminal that understands neither shows nothing but is not harmed — one that also ignores OSC
silently drops the sequence. On Linux, GNOME Terminal and several others route these to the desktop
notification daemon; in a bare `screen`/`tmux` session the notification goes to the multiplexer's owner, which
may or may not forward it. `terminal-features` / `allow-passthrough` (tmux) or enabling OSC passthrough in
your emulator makes it arrive.

Notifications are raised whether or not the terminal is **known** to be focused, including while you are
sitting in the chat that just finished — being on that chat is not a reason to withhold the alert you asked
for. Set `attention.viewing: "silent"` to restore the older rule, where a focused window already showing the
finished chat stays quiet. Focus reporting (`CSI ?1004h`) is not universal: tmux only forwards it with
`set -g focus-events on`, and some emulators never send it. When rally has not been told anything it treats
the focus as *unknown* and notifies anyway, so a terminal without focus reporting still works.

The popup and the sound are one decision: whenever an alert is raised, both channels fire (subject to
`attention.notifications` / `attention.sound`), and whenever it is withheld, neither does. A subagent session
is silent on both channels.

`attention.notifications` and `attention.sound` are **independent**: `{"notifications": false, "sound": true}`
is a valid "sound but no popups" setup and plays the sound without raising a notification (and vice versa).
Only turning *both* off disables the feature entirely.

Sound is **on by default** (`attention.sound: false` opts out) and needs a player on `PATH`:

- macOS: `afplay`
- Linux: `paplay` (PulseAudio/PipeWire), then `ffplay`, then `aplay` — the first one found is used
- None found: rally falls back to the terminal bell (`\a`)

`attention.sounds.<kind>` (with `attention.sounds.default` as the fallback) points at a file for a specific
kind: `question`, `permission`, `error`, `done`, `subagent_done`. A subagent session never raises a desktop
notification; it shows up only in the rail and the transcript.

When a kind is not configured, rally plays the desktop's own sound theme instead of only ringing the bell:
`done` → `complete.oga`, `error` → `dialog-error.oga`, `question`/`permission` → `message.oga`, from
`/usr/share/sounds/freedesktop/stereo`, with `bell.oga` as the fallback. The bell alone is not a reliable
default — it is a compile-time option, and a terminal built with it off (dwm's `st` ships `bellvolume = 0`)
swallows the `\a` byte silently, so `attention.sound: true` produced no audible feedback at all. Only a file
that actually exists is chosen, so a machine with no sound theme still reaches the bell.

The whole feature is also a built-in plugin: `/plugins` → `opencode.notifications` turns it off for the
running TUI without touching the config file.

## The background service

The TUI starts a background server, which keeps running after you quit, as upstream's does. Later `rally` runs and
web UI tabs connect to it instantly.

- **Address:** port 18107 (28894 on Windows). rally does **not** use upstream's 49374 — a running upstream
  holds that port, and sharing it made rally fail to start.
- **Stop it:** `rally service stop`.
- **Never start it:** `rally service set disabled true`. Every `rally` then behaves like `--standalone`.
- **Restart it:** after copying a new binary in place, run `rally service restart`. The installer and `rally upgrade`
  restart it for you.

## Try it safely

`scripts/rally-sandbox` runs `target/release/rally` with its own config, data, state and cache folders under
`~/.local/share/rally-sandbox`. It never touches your upstream data:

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
| `RALLY_TOOL_SCHEDULE` | Tool-call scheduling: dependency-aware ordering is on by default (conflicting calls in one step keep call order, independent calls stay parallel); `legacy` restores all-parallel execution |
| `RALLY_FLAGS` | Advanced-config function opt-outs, e.g. `RALLY_FLAGS=-automations,-sandbox`; functions are always on by default (see [Functions](#functions-always-on)) |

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

When they're needed, rally downloads these into rally's own cache folder, the same way upstream does:

| Download | When |
|---|---|
| `ripgrep` | glob and grep, if `rg` isn't installed |
| Bun 1.4.4 | Plugins or AI SDK packages only (or set `RALLY_BUN_PATH`) |
| `opencode-pty` helper | Persistent terminals |
| npm packages | Plugins and AI SDK providers |

## Troubleshooting

Logs are in `~/.local/share/rally/log/rally.log`.

| Problem | What to do |
|---|---|
| A run ended before its tasks were done | `sh scripts/why-stopped.sh ses_…` shows, read-only, how the session's last runs ended: interrupted, model finished, or failed with a message |
| A process crashed | Every panic is logged as `panicked` with its message and source line: `grep panicked ~/.local/share/rally/log/rally.log` |
| The background service stopped | An open TUI starts it again by itself; `/restart` restarts it by hand. A stop by signal is logged as `server stopping signal=SIGTERM` (or SIGHUP, SIGINT); if that line is missing, it was killed with SIGKILL |
| The service dies when you log out of SSH | If `loginctl show-user "$USER" -p KillUserProcesses` says `yes`, run `loginctl enable-linger "$USER"` |
| The terminal is garbled after the TUI died | On a crash or a catchable signal, the TUI restores the terminal before exiting, like upstream. SIGKILL (for example from the out-of-memory killer) can't be caught: type `reset` and press Enter |
| `rally` still runs an old version after an upgrade | `command -v rally` shows which copy runs; remove the older one from your `PATH` |
