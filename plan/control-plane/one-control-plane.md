# One control plane: your config, every environment

> **Superseded — see [`README.md`](README.md).** This was the first
> draft and two of its premises were wrong: it assumed a single fixed "control
> machine" (the role actually follows you, so every PC is one), and it said
> OAuth logins cannot travel (`CredentialValue::Oauth` is accepted by
> `resolve_with`, so they can). Kept for the reasoning, not as a spec.


## The idea, stated plainly

You sit at your home PC. Everything you *configure* — providers, models, keys,
agents, MCP servers — lives there, once. Every other machine (`scraping`, work
servers, the laptop) is **a place where work runs**, not a place you configure.
Adding an `hms` key today means editing `rally.json` on every server and
restarting it. It should mean editing it once, on your PC.

The rail already gives you the control plane: one panel, every environment's
live chats, `alt+1…9` to jump to any active chat anywhere, and a click that
switches to it. The missing half is **configuration ownership**.

## Control already works. Configuration is what does not.

This matters, because it narrows the problem a lot. When the TUI switches to an
environment, `rally_connect::http::start()` opens a local proxy whose router is
`Router::new().fallback(any(proxy_handler))` — **every** path, not a known list.
So the TUI is already driving the *real* `/api/...` surface on `scraping`: its
sessions, its prompts, its files, its permissions. That is full control, and it
is verified working today (a chat created through the proxy exists on
`scraping`, 404s here; its replies stream back live).

So "control the rally on the server from my PC" is **done**. What is missing is
that the server answers with **its own** configuration. Verified, same request,
two machines:

```
GET /api/provider/cantrust
  home PC   -> 200  {"settings":{"baseURL":"https://api.cantrustai.xyz/v1"}, ...}
  scraping  -> 404  {"_tag":"ProviderNotFoundError","providerID":"cantrust"}
```

Your `hms*` and `cantrust` accounts are not reaching the server's path. The
sessions, files and shells *should* stay on the server — that is the point of
having servers. Only the configuration is in the wrong place.

## What the code does today

Each machine reads its own config, from its own disk:

```
~/.config/rally/rally.json   (written by rally; the only file it writes)
~/.config/rally/rally.jsonc
opencode.json[c]             (read-only fallback)
```

`crates/rally-config/src/load.rs::load()` turns these into a `Vec<Entry>`, and
`fold.rs` flattens that into the effective `providers` map. Nothing crosses the
relay. `docs/ENVIRONMENTS.md` says the quiet part out loud:

> Copy the `providers` block to another machine if it should use the same
> endpoints.

That manual copy is why the two machines have drifted:

| | home PC | `scraping` |
|---|---|---|
| has | `cantrust`, `ollama` | `100milionseek` |
| missing | `100milionseek` | `cantrust`, `ollama` |

A model call on `scraping` uses `scraping`'s keys, from `scraping`'s config, in
`scraping`'s process. There is no `remote_provider`, no config sync, no model
proxy. `docs/FLEET.md` stops at phase C (replying to permissions).

**But the machinery to do it properly already exists**, unused for this:

1. `Entry::Document { path: None, .. }` — a config document with **no file on
   disk**. Config does not have to come from a path.
2. `Entry::Document { integration: Some(IntegrationSource { .. }) }` — a
   document that arrives from a connection rather than a file. `integration.rs`
   already builds these with `make()`, and `load()` already assigns them lower
   authority than your own files (`integration.use` decides whether they may
   supply anything at all).
3. `location.reload` — re-reads config at runtime, no restart.
4. The relay + `ChatOp::Http` streaming, verified working today: a live
   encrypted pipe from your PC to any environment.

So this is not a new subsystem. It is one new source of config documents, fed
over a pipe that already exists, into a slot that already exists.

## The design: config is a source, not a file

Add **one** config source, highest-effort/lowest-authority, called the
**control config**. On a machine that has one, it contributes a virtual
`Entry::Document` exactly like an integration document:

```
[control machine]                         [environment]
~/.config/rally/rally.json                ~/.config/rally/rally.json
        │                                          │
        │  providers + keys, sealed over relay     │  local overrides win
        └──────────────► ChatOp::Config ───────────┘
                              │
                              ▼
                   Entry::Document { path: None }
                   (in memory, never written to disk)
```

Three properties make this safe and predictable:

- **It is never written to disk on the environment.** `rally` still writes only
  its own `rally.json`. The control config lives in memory, so it dies with the
  process and never dirties a server's config directory.
- **Your environment's own `rally.json` still wins.** Control config is a
  fallback below local files, so a server can always override one model or add
  a machine-specific endpoint. "One place" without "no escape hatch".
- **It is opt-in and per-machine.** A server only fetches it if it was told to.
  Nothing changes for machines you have not opted in, which keeps
  `rally connect` working for people who never want this.

### Why memory and not a copy on disk

Option 1 from our earlier exchange. The alternative — push `rally.json` to each
server and let it save — is simpler and works offline, but it writes your API
keys to every server's disk, and a disk is a much longer-lived thing than a
process. Memory is the smaller blast radius. The cost: **the control machine
must be reachable when an environment runs a model.** For a laptop on a train,
that is a real limitation, and it is the honest reason to keep a local
`rally.json` fallback rather than making the environment depend on you.

### What travels, and what must not

Only what is actually configuration:

| Travels | Stays home |
|---|---|
| `providers` (baseURL, model list) | the credential store, OAuth tokens |
| per-provider `apiKey`/`authToken` settings | `connect.json` secret/token |
| `models`, `variants` | anything under a `path` |

The OAuth row is the interesting one. `chatgpt`/`codex`/`claude` logins live in
a **credential database** (`credentials/store.rs`), not in `rally.json`, and
`integration.rs::make()` deliberately strips credentials from remote documents
because "the connection supplies credentials". So a naive port gets you the
`hms`/`cantrust`/`ollama` endpoints but **not** your ChatGPT or Claude logins —
those need a separate decision, and I would keep them local in phase 1 rather
than ship half-working auth to five machines.

## Phases

**Phase A — serve the config.** `ChatOp::Config` on the control machine returns
the providers block of its own effective config. The environment fetches it on
startup and on `location.reload`, and adds it as a virtual `Entry::Document`
below local files. Tests: an environment with no providers of its own reports
the control machine's; a local `rally.json` provider of the same id overrides
it; nothing is written to the environment's config directory.

**Phase B — the TUI shows it.** The environment picker marks machines running
on control config (`scraping · control config`), and the model picker lists the
control machine's models there. Without this it is invisible magic, which is
worse than a manual copy.

**Phase C — decide about agents and MCP.** Agents, commands and skills are
Markdown files in a *directory* (`Entry::Directory`), not a document — they
need a different transport, and a remote source must never be able to run a
command on the environment (`make()` already refuses local MCP servers for this
reason). I would do this only after A and B are in use, because I suspect you
will find the provider list was 90% of the pain.

**Phase D — a switch.** `rally connect config --from <machine>` to opt an
environment in, `--clear` to go back to fully local.

## What I want your view on

1. **Phase A alone** covers the `hms`/`cantrust`/`ollama` problem — the one that
   actually bit you. Do you want agents/MCP in scope now, or later?
2. **The reachability cost**: with control config, a `scraping` chat cannot run
   a model while your home PC is offline. Accept that, or should the
   environment cache the last config it received (a file, and therefore a
   written copy — the thing I argued against)?
3. **ChatGPT/Claude logins** — leave them per-machine for now, or is "all my
   models work everywhere" the actual requirement?

My recommendation: **A, then B, and stop.** It fixes the drift you hit, keeps
keys off server disks, and does not promise agent sync before we know it is
needed.
