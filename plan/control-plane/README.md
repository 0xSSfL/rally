# Control plane: your config everywhere, servers hold none

> **Status: landed.** A1/A2 (`ChatOp::TurnConfig`, per-turn credential and provider carry) and B/C/D
> are on `main` — see `crates/rally-core/src/turn_config.rs`, `crates/rally-tui/src/app/local_models.rs`,
> `crates/rally-tui/src/app/input.rs`, `crates/rally-tui/src/app/fleet.rs`, and
> `crates/rally/src/commands/connect.rs`. **Phase E is landed too**: `rally connect config
> grant|revoke|list` is wired in `crates/rally/src/cli/spec.rs` (the `config` group) and dispatched in
> `crates/rally/src/commands/mod.rs`, over the trust block in `crates/rally-config/src/fleet.rs`.
> Every phase in this document is built; nothing here is outstanding. This file is kept as the
> design record; the details below describe what shipped, with the notes from implementation added
> where the text was wrong.

Design + implementation plan. Verified against `main` at `f034111`.

**This file is the spec.** The other two in this folder are earlier drafts, kept
for the reasoning and marked superseded:

| file | status |
|---|---|
| `README.md` (this) | **current** — the design and the phases to build |
| `one-control-plane.md` | superseded — assumed a fixed "control machine"; the role follows you |
| `control-plane-schema.md` | superseded — carried full provider definitions every turn; A1 carries only the credential |

## The shape, in one sentence

**The PC you are sitting at is the control plane.** It holds config, and it
also executes its own chats. Every server is a slave: it executes work in its
own files, and holds **no** provider config. When you drive a remote chat, the
provider config travels with the turn, is used in the server's memory, and is
dropped when the turn ends.

There is no canonical config, no sync, no "primary machine". Work and home
each keep their own providers and their own models. They are usually the same
set by coincidence — the design must not depend on that.

```
  AT WORK                                  AT HOME
  ┌───────────────────────┐                ┌───────────────────────┐
  │  work PC              │                │  home PC              │
  │  CONTROL + EXECUTOR   │                │  CONTROL + EXECUTOR   │
  │  its own providers    │                │  its own providers    │
  │  its own chats        │                │  its own chats        │
  └──────────┬────────────┘                └──────────┬────────────┘
             │ carries ITS config                      │ carries ITS config
             └────────────────┬────────────────────────┘
                              ▼
      ┌──────────┬──────────┬──────────┬──────────┐
      │ scraping │  zsync   │   dev    │   prod   │
      │  SLAVE   │  SLAVE   │  SLAVE   │  SLAVE   │
      │ files    │ files    │ files    │ files    │
      │ shell    │ shell    │ shell    │ shell    │
      │ NO CONFIG│ NO CONFIG│ NO CONFIG│ NO CONFIG│
      └──────────┴──────────┴──────────┴──────────┘
```

## What already works (verified today, not planned)

- Switching env opens a proxy whose router is `Router::new().fallback(any(proxy_handler))`
  (`crates/rally-connect/src/http.rs:694`) — **every** `/api/...` path is
  forwarded, not a fixed list. Full control of a remote server already exists.
- SSE streaming through the relay works (a live `session.reasoning.delta`
  observed through the proxy).
- `alt+1…9` jumps to the Nth active chat across all envs, switching env
  automatically.
- A model change is a label, not a rewrite: `sessions.switch_model`
  (`crates/rally-core/src/session.rs:301`) commits `SessionEvent::ModelSelected`
  and touches no messages. **A chat continues across a model change.**

## What is missing, precisely

```
GET /api/provider/cantrust
  work PC   -> 200  {"baseURL":"https://api.cantrustai.xyz/v1"}
  scraping  -> 404  {"_tag":"ProviderNotFoundError","providerID":"cantrust"}
```

A remote chat resolves its model against the **server's** config. So a chat on
`scraping` can only use what `scraping` has.

## The key discovery that makes this small

`rally` already has **per-call credential injection**:

```rust
// crates/rally-ai/src/catalog/resolve.rs:503
pub fn resolve_with(&self, provider_id, model_id, variant,
                    credential: Option<&CredentialValue>,
                    options: &ResolveOptions) -> Result<ResolvedModel, ResolveError>

// :354  when a credential is supplied, disk keys are stripped first
let mut settings = if credential.is_some() {
    omit(&mapped, &["accessToken", "apiKey", "authToken"])
} else { mapped };
// :358  then the credential is injected
for (k, v) in native_credential_settings(&resolved.provider_id, &specifier, credential) { ... }
```

`native_credential_settings` handles `Key { key }`, `Oauth { access }` and
`External`. So there is an existing, correct seam for "use this key for this
one call, not the one on disk".

Combined with a measured fact — **you have 19 providers totalling 5.7 KB**,
and 18 of 20 ids already exist on both machines — this splits into two
slices of very different size:

| slice | who needs it | size |
|---|---|---|
| carry the **credential** for a provider the env already has | `hms1…18`, `opencode` — 18 of 20 | tiny |
| carry the **provider definition** (baseURL, package, models) for one the env lacks | `cantrust`, `ollama`, `100milionseek` | small |

## The one real constraint: prompts are durable

A prompt is admitted then scheduled asynchronously:

```rust
// crates/rally-core/src/inbox.rs:187  admit()
bus.commit_one(SessionEvent::InboxEnqueued { session_id, inbox_id,
    item: InboxItem { kind, payload, delivery } })?;
```

`SessionPromptBody` has a `metadata: Option<JsonObject>` field — but anything
put there is **written to the event log, which is the server's disk**. That is
exactly what this design forbids.

**Therefore the carry must not travel in the prompt body.** It must be an
in-memory override on the server, consumed by the turn and dropped.

## Architecture

```
  work PC (control + executor)                 scraping (slave)
       │                                            │
       │ 1. user picks hms1                         │
       │    resolved in WORK's config               │
       │                                            │
       │ 2. chat.turn ────────────────────────────► │
       │    { session,                              │
       │      credential: { hms1: Key{..} },        │
       │      providers:  { cantrust: {..} } }      │ 3. store in an in-memory
       │                                            │    TurnOverride, keyed by
       │                                            │    session, TTL-bounded
       │                                            │
       │ 4. POST /api/session/{id}/prompt ────────► │
       │    (over the same proxy, as today)         │
       │                                            │ 5. the runner resolves the
       │                                            │    turn and finds the override
       │                                            │
       │                                            │ 6. run: tools execute HERE,
       │                                            │    on scraping's own files
       │                                            │
       │ 7. ◄──── live tokens (SSE) ─────────────── │
       │                                            │
       │                                            │ 8. turn ends -> override
       │                                            │    dropped, never on disk
```

### Why a separate op and not the prompt body

- The prompt body is durable; the override must not be.
- `chat.turn` is a relay frame, sealed end-to-end, and not persisted by the relay.
- The override is small (5.7 KB worst case, vs `MAX_HTTP_BODY` = 4 MiB).

### Why not inject into the catalog

`build_catalog_at` (`crates/rally-core/src/models.rs:658`) builds a catalog per
**location**, caches it under a fingerprint, and shares it with that location's
own chats. Injecting a carried config there would hand your keys to every chat
on the server — including ones the server itself runs. The override must be
applied at **turn resolution**, not catalog build.

## Wire schema

### New `ChatOp` variant

`ChatOp` is the tagged enum in `crates/rally-connect/src/chat.rs:79`.

```rust
/// Provider configuration the caller supplies for the turns it drives. It is
/// used for those turns only: never written to disk, never merged into this
/// machine's config, never visible to this machine's own sessions. Absent, the
/// machine uses its own providers exactly as today.
#[serde(rename = "chat.turn")]
TurnConfig {
    /// The session whose next turns use this. It must already exist here.
    session: String,
    /// Replace the credential for providers this machine already has.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    credentials: IndexMap<String, CredentialValue>,
    /// Define providers this machine does not have at all.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    providers: IndexMap<String, ProviderConfig>,
    /// How long the override lives if no turn consumes it. Default 60s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ttl_secs: Option<u64>,
}
```

`CredentialValue` is reused verbatim from
`crates/rally-ai/src/credentials/mod.rs:39` — `Key`, `Oauth`, `External` — so
OAuth logins work too, which the earlier draft wrongly excluded.

`ProviderConfig` mirrors `rally_config::schema::Provider`
(`crates/rally-config/src/schema.rs:1664`) minus `env` and `canonical` (both
would resolve against *the server's* environment/catalog and silently change
meaning).

### Response

```jsonc
{ "ok": true, "data": { "session": "ses_…", "expires_in": 60 } }
```

### Opt-in, on the server's own config

```jsonc
{
  "fleet": {
    "accept_turn_config": true,   // default false
    "trusted_devices": []          // explicit ids; empty = any device in the group
  }
}
```

Default off: an unconfigured server behaves exactly as today, and
`rally connect` keeps working for anyone who never wants this.

**Trust decision still open.** `trusted_devices: []` meaning "anyone in my
relay group" is loose — a compromised account in the group could hand a server
an arbitrary `baseURL`. Recommend an explicit id list as the default, with the
group rule as a documented opt-in.

## Server-side override

```
crates/rally-connect/src/<new>: TurnOverrides { map: Mutex<HashMap<String /*session*/,
                                                          Entry { credentials, providers, expires }>> }
```

- Installed by `ChatOp::TurnConfig` via the heartbeat's op handler (the same
  path `chat.http` uses).
- **Consumed, not read, by the turn** — the entry is taken when the turn starts.
  A second prompt without a fresh `chat.turn` falls back to the server's own
  config, which is the correct default.
- TTL-bounded so an unconsumed override cannot outlive the intent.
- Dropped on expiry, on process exit, and on session removal.

### Where the turn reads it

`crates/rally-core/src/runner.rs:758` is the single point a turn resolves its
model:

```rust
let resolved = self.models
    .resolve_for_session(Some(&sel.location.key), &catalog, &sel.session.id,
                         session_model.as_ref(), config_model.as_ref(), kind, &sel.agent.id)
```

`resolve_for_session` → `resolve_selected` → `resolve_with(.., credential, ..)`.
The override supplies the `credential` argument (and, for a provider the catalog
lacks, contributes a turn-local catalog overlay).

## Phases

### Phase A1 — carry the credential (solves 18 of your 20 providers)

No provider definitions travel; only the key. Works for `hms1…18` and
`opencode`, which both machines already have.

- `ChatOp::TurnConfig` with `credentials` only.
- Server: `TurnOverrides`, TTL, consumed per turn.
- TUI: on a remote session, attach the current model's credential to the turn.
- **Tests**: a turn on a peer uses the supplied key rather than the one on its
  disk; the supplied key never appears in the peer's config directory or DB
  after the turn; an override older than its TTL is ignored; a turn with no
  override falls back to the peer's own config.

### Phase A2 — carry the provider definition

Needed for `cantrust`, `ollama`, `100milionseek`.

- `providers` in `chat.turn`, merged as a **turn-local** catalog overlay
  (not into `build_catalog_at`'s cached catalog).
- `env` and `canonical` refused with a clear error.
- **Tests**: a provider absent from the peer's config resolves from the carried
  definition; a provider that exists in both is overridden by the carried one
  for that turn only; the peer's own session in the same location still sees
  only its own providers (proves no leak).

### Phase B — the model picker tells the truth

Today the picker calls `GET /api/model` (`crates/rally-tui/src/api/mod.rs:239`),
which goes through the proxy and answers with **the server's** catalog. So a
model that exists only on your PC cannot be picked for a remote chat.

- Picker lists: **your PC's models ∪ the env's models**, deduplicated, with the
  provenance marked (`hms1` vs `hms1 · from this PC`).
- **Tests**: a model only on the PC appears for a remote session; selecting it
  attaches its credential/definition to the turn; a model only on the env is
  still selectable.

### Phase C — do not pin a remote session's model

`switch_model` persists `ModelSelected` on the server's session row. That means
the chat's model follows *the last PC that touched it* — so a chat pinned to
`hms1` at home hard-errors at work with `ModelError::Unavailable`.

- For a **remote** session, the model choice is stored locally in
  `model_selection` (`crates/rally-tui/src/app/mod.rs:286`, already keyed
  `{session}:{agent}`) and never sent as `session.switchModel`.
- The effective model is what *this PC* chose, so work and home never inherit
  each other's choice, and nothing about your choice lands on the server.
- **Tests**: switching model on a remote session makes no
  `POST /api/session/{id}/model`; two PCs' local choices for the same remote
  session differ without touching the server.

### Phase D — click a remote rail row (the original gap)

`crates/rally-tui/src/app/fleet.rs:1423` registers a hit target only when
`chat.machine.is_none()`, so remote rows are not clickable. A partial attempt
exists in `wt/rail-click-jump` (+28 lines, never compiled, no tests) — treat it
as a sketch, not a base.

Design: register `fleet_hits: Vec<(Rect, usize)>` (index into
`selectable_rows`), and dispatch through `fleet_switch()` — which already calls
`apply_switch(&machine, Some(&chat))`. Never `Route::Session(id)`: that id
belongs to another server.

### Phase E — make the trust boundary explicit

`rally connect config grant|revoke|list` to manage `trusted_devices` on a
server without hand-editing JSON.

## Deliberately out of scope

| not doing | why |
|---|---|
| Config sync between PCs | you ruled it out; work and home may differ |
| A canonical provider set | there is no canon; the PC is the authority |
| Per-turn config for local chats | they already resolve against their own machine |
| Agents / commands / skills / MCP | `Entry::Directory` (Markdown on disk), not a document — different transport, and a remote source must never run a command on a server |
| A VPS "control box" | the role follows you; nothing needs to be always-on |

## The honest tradeoffs

1. **A remote chat can only use providers the driving PC has.** A chat pinned
   to `hms1` at home and opened at work needs one keystroke to re-pick — unless
   Phase C lands, which removes the problem instead of hiding it.
2. **Keys are in the server's RAM during a turn.** Sealed on the wire
   (end-to-end, the relay sees ciphertext), never on disk — but RAM is RAM. This
   is the deliberate choice over writing a copy to every server.
3. **No offline mode.** If your PC is not there, a turn you are driving cannot
   run. The server's own sessions keep working on its own config.
4. **The override is consumed.** A prompt sent without a fresh `chat.turn` uses
   the server's config. Silent fallback to a *different* provider is prevented
   (it fails as `ProviderNotFound`), but a same-id different-key fallback would
   not be — worth deciding whether to fail closed when a remote turn has no
   override.

## File ownership for dispatch (one agent per group per round)

| group | files |
|---|---|
| wire + server override | `crates/rally-connect/src/chat.rs`, `presence.rs`, new `turn_config.rs` |
| turn resolution | `crates/rally-core/src/runner.rs`, `models.rs`, `rally-ai/src/catalog/resolve.rs` |
| TUI picker + local model choice | `crates/rally-tui/src/app/input.rs`, `commands.rs`, `mod.rs`, `api/mod.rs` |
| rail click | `crates/rally-tui/src/app/fleet.rs`, `tabs.rs`, `fleet_tests.rs` |

## Verification, end to end

The scenario you described, run for real:

```
 1. at work, open the "workspace cleaner" chat on scraping
 2. it runs on hms20 (carried from work)          <- Phase A
 3. go home, open the same chat
 4. pick hms1 in the picker (it is listed)        <- Phase B
 5. send a prompt; it continues with full history <- already true
 6. back at work: it uses hms20 again             <- Phase C
 7. on scraping: no hms20/hms1 key anywhere on disk  <- assert, do not assume
```

Step 7 is the one to prove with a command, not by reading code.
