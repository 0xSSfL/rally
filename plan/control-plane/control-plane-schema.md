# Control plane — the schema

> **Superseded — see [`README.md`](README.md).** This draft carried
> the whole provider definition with every turn and put `providers` inside a new
> `chat.turn` op. The current design splits it: phase A1 carries only the
> credential (which `resolve_with` already accepts per call), and only A2 carries
> definitions. It also missed that prompts are durable, so the carry cannot ride
> in the prompt body.
>
> Companion: `one-control-plane.md` (also superseded). This is the concrete
> shape: wire types, config file keys, and the flow. Nothing is built yet.

## The model in one sentence

Your PC is the control plane. It holds the config. A session on `scraping`
runs *on scraping* — its files, tools and shells there — but the provider it
talks to travels from your PC, attached to the request for that turn, and is
never stored on the server.

```
 your PC (control)                              scraping (execution)
┌──────────────────────────┐                   ┌──────────────────────────┐
│ rally.json               │                   │ rally.json               │
│   providers: hms1..18    │                   │   (nothing from me)      │
│              cantrust    │                   │                          │
│              ollama      │                   │ session, cwd, shell, git │
│                          │                   │ files, tools, DB         │
│  ── model call ────────► │   ChatOp::Turn    │ ── runs the turn ──────► │
│     + provider config    │ ────────────────► │    with the config it    │
│       (endpoint + key)   │                   │    was handed, in memory │
└──────────────────────────┘                   └──────────────────────────┘
```

## Wire schema

### New `ChatOp` variant

`ChatOp` is the existing tagged enum in `crates/rally-connect/src/chat.rs`
(`#[serde(tag = ...)]`, variants `chat.list`, `chat.read`, `chat.fleet`,
`chat.reply`, `chat.http`). Add one:

```rust
/// One turn, run on this machine, with the caller's provider configuration for
/// the models it names. The config is used for this turn only: it is never
/// written to disk, never merged into this machine's config, and never reused
/// by a later request. Absent, the turn runs on this machine's own providers
/// exactly as today.
#[serde(rename = "chat.turn")]
Turn {
    /// The session to run in. It must already exist here (created via
    /// `chat.http` -> `POST /api/session`), so the turn cannot invent a path.
    session: String,
    /// The prompt for this turn.
    prompt: TurnPrompt,
    /// Provider definitions the turn may use, keyed by provider id. Empty means
    /// "use this machine's own config", which is the behaviour every existing
    /// request already gets.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    providers: IndexMap<String, ProviderConfig>,
},
```

### Provider config — the exact shape to send

This mirrors `rally_config::schema::Provider` (`crates/rally-config/src/schema.rs:1664`)
field for field, minus `env` (see "What is refused"). Sending a subset is legal:
every field is optional.

```jsonc
{
  "hms9": {
    "name": "100M Seek 9",
    "package": "@opencode/ai/providers/openai-compatible",
    "settings": {
      "baseURL": "https://100milionseek.top/v1",
      "apiKey": "hms-…"                    // the secret, travels sealed
    },
    "models": {
      "deepseek-v4.1-flash-free": { "name": "DeepSeek Free · hms9" }
    }
  },
  "cantrust": {
    "name": "cantrust",
    "package": "@opencode/ai/providers/openai-compatible",
    "settings": {
      "baseURL": "https://api.cantrustai.xyz/v1",
      "apiKey": "ctai_…"
    },
    "models": { "…": {} }
  }
}
```

Rust side, so the compiler enforces it:

```rust
/// One provider definition carried with a turn. Field-for-field the config
/// `Provider` a local `rally.json` would declare, so a provider behaves
/// identically whether it was read from disk or handed in by the caller.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compatibility: Option<serde_json::Value>,
    /// `baseURL`, `apiKey`, … — the same free-form settings block config uses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<IndexMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<IndexMap<String, serde_json::Value>>,
}
```

### Refused fields

| field | why it is refused |
|---|---|
| `env` | it names a variable in *this machine's* environment; on the server it would read a stranger's value |
| `canonical` | it inherits a catalog definition from whichever catalog the server has, so the caller's intent would silently change meaning |
| any `path` | a turn carries config, never filesystem paths |

A turn that names a provider **not** in `providers` and **not** in the server's
own config fails with `ProviderNotFoundError` — the same error `cantrust` gives
on `scraping` today. No silent fallback to a weaker provider.

### Response

Plain `chat.response`, no new reply type:

```jsonc
{
  "ok": true,
  "data": {
    "session": "ses_…",
    "message": "msg_…",          // the assistant message id
    "outcome": "succeeded"        // or "failed", "interrupted"
  }
}
```

Streaming is **not** part of this: the turn is driven through the server's own
`/api/session/{id}/prompt`, and the caller watches progress on the SSE stream it
already has (`/api/event` through the proxy — verified working). One transport
for events, one for commands.

## Config file schema

The control PC needs no new keys: it already has the providers. **The server
needs one**, in its own `~/.config/rally/rally.json`:

```jsonc
{
  "fleet": {
    // Accept provider configuration from a control machine for turns it drives.
    // Default false: an unconfigured server behaves exactly as today.
    "accept_turn_config": true,
    // Optional: only these device ids may drive turns. Empty means any machine
    // in the same relay group, which is what `alt+1…9` already assumes.
    "trusted_devices": []
  }
}
```

Why a flag and not automatic: a machine that accepts config from anyone in its
group is one compromised account away from running arbitrary endpoints. The
flag makes turning it on a deliberate act, and `trusted_devices` narrows it
further. Default-off also means `rally connect` keeps working unchanged for
everyone who never wants this.

## Flow for one turn

```
TUI (on your PC)                          scraping
   │                                        │
   │ 1. POST /api/session ─── ChatOp::Http ─► create the session there
   │                                        │   (already works today)
   │                                        │
   │ 2. user picks model hms9               │
   │    resolve hms9 in YOUR config         │
   │    → ProviderConfig {baseURL, apiKey}  │
   │                                        │
   │ 3. ChatOp::Turn ──────────────────────► │
   │    { session, prompt, providers:{hms9}} │
   │                                        │ 4. build a route from the handed
   │                                        │    ProviderConfig, in memory
   │                                        │    (never written to rally.json)
   │                                        │
   │                                        │ 5. run the turn: tools execute
   │                                        │    HERE, on scraping's files
   │                                        │
   │ 6. ◄──────── session events (SSE) ───── │ 6. tokens stream back the
   │    live, through the proxy             │    normal way
   │                                        │
   │                                        │ 7. drop the handed config when
   │                                        │    the turn ends
```

## Schema for where model resolution happens

The seam is `Route` (`crates/rally-ai/src/route/mod.rs:54`): a route is an
`Endpoint { base_url, path, query }` plus `provider` and `defaults`, and
`Route::model(id)` refuses to build without a `base_url`. Today that base_url
comes from the effective config. With this design it comes from, in order:

1. the turn's handed `ProviderConfig`, if present;
2. else the server's own config;
3. else fail with `ProviderNotFoundError`.

That is a single lookup change, not a new provider stack — the config *shape*
is identical, so everything downstream (catalog, compatibility, protocol
adapter) is untouched.

## What this design deliberately does not do

- **No config sync.** Nothing is pushed, cached, or written on the server. Delete
  the turn and no trace of your keys remains.
- **No offline mode.** If your PC is not there, there is no turn to run — which
  is correct, because the turn is *yours*. A server can still run its own
  sessions on its own config, exactly as now.
- **No credential-database transfer.** OAuth logins (`chatgpt`, `codex`,
  `claude`) live in the credential store, not in `rally.json`. Phase 1 carries
  only `settings.apiKey`-style providers (`hms*`, `cantrust`, `ollama`). Those
  logins keep working per-machine, and making them portable is a separate
  decision with its own security shape.
- **No agents, commands or skills.** Those are `Entry::Directory` (Markdown
  files on disk), not a document, so they need a different transport — and a
  remote source must never be able to run a command on the server.

## Migration and compatibility

- `chat.turn` is a **new** variant: an old peer that receives one fails to
  deserialize and answers with the existing error path, rather than
  misinterpreting it. Version-gate it the way `chat.http` gated `stream_id`
  (additive field, older peer gets the old behaviour).
- No config file migration. A server without `fleet.accept_turn_config` refuses
  turns carrying `providers` and says why.
- Nothing in `rally.json` is renamed, so `docs/ENVIRONMENTS.md`'s "copy the
  providers block" instruction stays valid as the fallback for anyone who would
  rather keep a local copy.
