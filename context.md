# context.md — rally project context

Read this first. `AGENTS.md` has the workflow rules, `docs/phases/` is the record of each change.

## What rally is

**One agent, in one place, over all your models.** rally is its own agent — its own
sessions, its own database, its own config — that can drive any provider you have
access to and switch between them freely:

- **opencode** (Zen free models included), **opencode-go**, **OpenCode Console**
- **ChatGPT / Codex** (the OpenAI account you already pay for)
- **Claude** (Anthropic API and Claude Code)
- **your own** OpenAI-compatible endpoints, local runtimes, and anything models.dev lists

It runs as a TUI, a server, and a CLI, and it connects every machine you own into one
list so you can work on any of them from any of them.

## The rule that shapes everything

> rally owns its data. It **reads** from other tools; it never shares their storage.

- Own config: `~/.config/rally/`
- Own data: `~/.local/share/rally/`
- Own state: `~/.local/state/rally/`
- Own cache: `~/.cache/rally/`

`crates/rally-util/src/global.rs` (`APP = "rally"`) resolves all of these. Every path is
XDG-derived and overridable (`XDG_*`), so nothing is hard-coded to a home directory.

**Never** read or write another tool's data directory. Concretely: rally does not open
upstream's database, does not write into `~/.config/opencode/`, and does not touch
`~/.local/share/opencode/`. This is a hard requirement, not a preference.

### What is deliberately shared (upstream compatibility)

These are file *formats* and *names*, not another tool's storage:

| Surface | Why it stays |
|---|---|
| `rally.json` / `rally.jsonc` | rally's own provider/model config; it reads and writes these |
| `opencode.json` / `opencode.jsonc` | read-only fallback names, so an upstream-format config still loads |
| `.opencode/` project dir | rally's own project-level config directory |
| `rally.db` | rally's own database file inside `~/.local/share/rally/`; upstream's *schema*, so sessions round-trip |
| `OPENCODE_*` env vars | so scripts and CI written for upstream keep working |
| `@opencode/ai/providers/*` package ids | the provider catalog keys |
| `opencode` in the version line, HTTP headers, `OpenCode Zen` provider name | the wire protocol is upstream's |

The schema is upstream's; the file name and the directory are rally's own. A
pre-rename `opencode.db` inside `~/.local/share/rally/` is adopted once at
startup (renamed to `rally.db`), and a stale foreign `rally.db` in the way is
moved aside as `rally.db.legacy-<timestamp>` — never deleted.

## Layers

```
crates/rally-tui      ratatui UI: sessions, transcripts, dialogs, the mini client
crates/rally-voice    microphone capture, energy VAD, warm local STT worker (voice dictation)
crates/rally          binary: CLI spec, commands, wizard
crates/rally-server   HTTP server, SSE, session lifecycle
crates/rally-core     sessions, messages, prompts, v1 import, claude agent bridge
crates/rally-ai       provider catalog, protocols, credentials, model resolution
crates/rally-tools    the agent's tools (read, write, shell, subagent, mcp, …)
crates/rally-storage  SQLite
crates/rally-connect  relay: presence, multi-account, encrypted file sync
```

19 crates total. `crates/rally-ai/src/catalog/` is where providers and models live;
`crates/rally-tools/src/tools/subagent.rs` is where one model can dispatch another.

## Providers and integrations

The catalog is built from **models.dev** (`https://models.opencode.ai` by default,
`crates/rally-ai/src/catalog/models_dev.rs`). rally never asks another CLI what models
exist — it fetches the catalog itself.

Provider families present:

- `opencode`, `opencode-go` — Zen models. Signed out, the **free** models stay enabled
  and lead the list (`PREFERRED_FREE` in `catalog/registry.rs`). This is how "use
  upstream's free models through rally" works: no upstream install required.
  "OpenCode Console" is one of the `opencode` integration's sign-in methods
  (`credentials/flows/console.rs`, `INTEGRATION_ID = "opencode"`), not a separate
  provider id.
- Native hosted `opencode` / `opencode-go` language-model HTTP uses Bun networking for the free
  tier by default: an anonymous request (no credential, or the free tier's `Bearer public`) is
  what the official gateways refuse on the Rust client, so it needs no configuration. A request
  carrying a real credential stays on Rust. `RALLY_ZEN_BUN_TRANSPORT=1` forces Bun for every
  eligible host and `=0` forces Rust everywhere. Rust still compiles requests,
  applies hooks, parses SSE and classifies errors. The rally-owned stdin/stdout helper is
  selected only for those canonical families on official HTTPS hosts; other providers stay
  Rust. Plugins and this helper share the pinned resolver in `rally-util::bun` (plugin
  reexports are retained). Runtime data stays in rally's cache; no upstream install is used.
  This is unofficial compatibility, not a quota bypass. Client certificates and redirects
  fail explicitly on the optional path; details and bounds are in `crates/rally-ai/README.md`.
- `openai` / `chatgpt` / `codex` — ChatGPT and Codex account logins
  (`credentials/flows/{chatgpt,codex}.rs`), plus API keys.
- `anthropic`, `google`, `github-copilot`, and the long tail in
  `catalog/native.rs` (`host_table`) — deepseek, moonshot, zai, minimax, bedrock,
  vertex, cloudflare, fireworks, baseten, cohere, and so on.
- Local runtimes: LM Studio, Ollama, vLLM (`catalog/local.rs`).
- **Your own**: any OpenAI-compatible `baseURL` declared as a provider in
  `~/.config/rally/rally.json`.

### Adding an integration

In the TUI, `/connect` opens the integration dialog
(`crates/rally-tui/src/app/integration.rs`): the popular list first (`PRIORITY`:
opencode, opencode-go, openai, github-copilot, anthropic, google), then every other
provider from the catalog. Each one offers its methods — API key, browser OAuth,
device code, pasted code, external credential source, or a login command — plus an
**"Add account"** row to keep several accounts per provider and switch between them.

For a provider the catalog does not know, declare it in config:

```jsonc
// ~/.config/rally/rally.json
{ "provider": { "my-endpoint": { "npm": "@ai-sdk/openai-compatible",
    "options": { "baseURL": "https://api.example.com/v1", "apiKey": "{env:MY_KEY}" },
    "models": { "my-model": { "name": "My Model" } } } } }
```

### Switching models

`set_model` (`crates/rally-tui/src/app/mod.rs`) swaps the model for the current
session; `switch_model` persists it through the server. Any model from any provider is
one selection away — that is the point of the product.

### Several accounts on one provider

A provider (integration) can hold any number of stored accounts, each with a `label`
(`credential` rows in rally's own DB). `rally auth login <id> --label work` adds a row
rather than overwriting; labels are unique per integration. The selected account is the
store's `active` row and is resolved by `Integrations::active` → `Models::credential()`,
so switching affects every session using that provider. It is deliberately **per
integration, not per session**: `session_v2` / `session_message` / `SessionInfo` carry no
credential field, so per-session pinning would need a schema migration.

### Provider router (failover)

`crates/rally-core/src/router.rs`, opt-in through the `router` key in `cli.json`
(`enabled`, `chain`, `on`). It is a **reactive** router: the runner intercepts both
failure paths (`Outcome::Retry` and the non-retryable `StepError::Failed`) and, when the
classified reason is in `on` (`rate_limit`/quota, `auth`, `overloaded`, `unreachable`,
`timeout` — never `other`), re-runs the step on the next chain entry in the same turn.
The user's model is tried first, each entry at most once per turn, the retry budget
resets, and the switch is announced in the transcript as a synthetic event. It does not
poll providers for remaining quota: most expose no such endpoint, and the only real
source today is OpenCode Console via `usage_limits.rs`.

### Per-credential scheduler (slots + quota)

`crates/rally-core/src/scheduler.rs`, opt-in through `router.account_scheduler` in
`cli.json` — **independent of `router.enabled`**, because it is pre-emptive rather
than reactive. Two mechanisms:

- **Slot pool.** At most `DEFAULT_SLOTS` (5) requests in flight per credential,
  keyed by `(integration_id, label)`. A sixth request waits instead of being sent and
  getting a `429`. The permit is taken inside `step::attempt` around the HTTP stream
  and released by its guard on success, error and cancellation, so it counts
  in-flight *requests*, not steps. The pool lives on `App` (one per process), not a
  `static`.
- **Quota-aware sticky chooser.** The session keeps its key while it has headroom and
  a free slot; otherwise the turn moves to the key with the most remaining quota. It
  never changes the model, only the label, so prompt caching survives the move.
  Quota comes from `GET {baseURL}/models` (zero tokens, `User-Agent: curl/8.5.0`,
  `x-quota-*` headers), cached 60s (15s after a failure) and refreshed in the
  background — never on the request path. A failed read is "unknown", which is not
  "exhausted": it must never cost a turn its key.

When the reactive router has nothing to offer, a failed step is handed to the
scheduler, which moves to another key of the same integration — that is the whole
recovery when failover is off. Known gap: credential selection is the store's
`active` row, not per session (`session_v2` has no credential column), so two
sessions on one integration share a choice. See `docs/phases/67-*.md`.

### Usage

`crates/rally-core/src/provider_usage.rs` is the single aggregation — provider → model →
credential label, plus one bucket per local day (empty days included) for the chart.
Shared by `rally usage` (reads rally's SQLite directly, so it works offline) and the
TUI's `/usage` dashboard (`crates/rally-tui/src/ui/usage_view.rs`, chart in
`ui/chart.rs`). Live remaining quota is a `QuotaSource` implemented only for OpenCode
Console; anything else shows recorded totals and says it reports no quota.

### Cross-provider subagents

`subagent.rs` takes `model: "providerID/modelID"` (optionally `#variant`) and resolves
it against the live catalog, so a Claude session can dispatch a GPT subagent, or an
upstream free model can dispatch one on your own endpoint. Agent definitions are
markdown under `{agent,agents}/**/*.md` in a config root
(`crates/rally-config/src/sources.rs`), i.e. `~/.config/rally/agent/*.md` or
`.opencode/agent/*.md` in a project.

A child is either **fresh** (today's behaviour: it sees only the prompt) or **forked**
(`context: "fork"`), which seeds it with the parent's *completed* turns. The seed is prose
only — user text and assistant text; tool calls, tool results and reasoning are dropped
(`subagent_backend::transcript`), so a child inherits what the parent said, not what it saw.
The cut is at the last assistant message with a terminal finish, so the in-flight turn that
spawned the child is never included.

The spawn goes through `subagent_backend::Backend`, with two in-process impls (`InProcess`,
`InProcessFork`), so an out-of-process backend is one trait impl rather than a second
hardcoded branch. The tool is not the authority, though: `rally-core` depends on
`rally-tools`, so the checks the tool cannot make are `ToolHost` methods it calls —
`session_transcript`, `subagent_spawn_allowed` (lineage authority),
`subagent_running`, `session_children`, `session_set_name`. Names are claimed among the
caller's children by reading the siblings and writing after the child exists; that is not
atomic (no compare-and-set on metadata) and is deliberate — a name is a handle, not a lock.
A team (Lead → teammate) needs `experimental.subagent_depth: 2`; the default `1` allows only
one level.

Phase C adds four control tools in `crates/rally-tools/src/tools/subagent_control.rs` —
`list_agents`, `send_message`, `interrupt_agent`, `wait_agent` — so a Lead can see, steer, stop
and wait on its own subtree. Authority is a runtime descendant walk; the tools are advertised
only to a lead (`DefinitionContext::session_is_task_root`, wired in `rally-core::runner`), and
the runtime check refuses a direct call from a leaf anyway. `wait_agent` subscribes through
`ToolHost::session_event_subscribe` (implemented by `CoreHost` over the session bus) and
returns `{"status":"timeout"}` as a successful result, never an error. "Task root" currently
falls back to depth 0 because no metadata marker is written yet.

Phase D adds task isolation. `subagent` takes `workspace: "shared" | "task"` (default `shared`)
plus a `task` slug; every child naming the same task is created in **one** worktree on **one**
branch, keyed by `subagent-task:<root session>:<task>` in rally's own kv under a per-key mutex, so
two simultaneous first-claimants cannot both run `git worktree add` and a later child reuses the
stored directory. A worktree that cannot be created is a typed error — never a silent fallback to
the Lead's directory. The worktree gets `.rally/team.md` (objective, stop condition, branch, merge
order, one append-only section per agent), excluded through the worktree's own
`.git/info/exclude`; the repository's `.gitignore` is never modified.

Three tools make the shared checkout usable: `claim` / `release` / `claims` publish which paths an
agent intends to work on (`subagent-claim:<root>:<absolute path>` in kv, 10-minute expiry, never
reporting an expired claim as held), and `list_agents` reports each child's claims.
`write` / `edit` / `patch` consult a claim before mutating; enforcement is off by default and
`experimental.subagent_claim_enforce` turns it into `FILE_CLAIMED_BY: <owner> (expires …)`. A
task child's completion notice adds `Task branch`, `Claimed paths` and `Diffstat` lines computed at
delivery time, so the Lead merges one branch per task and rally still never merges on its own.

Phase E adds the shared task board, `crates/rally-tools/src/tools/team.rs` —
`team_task_create` / `list` / `get` / `update`, stored under `team:<root>:task:<n>` in kv. It exists
for work a written file cannot carry safely: `.rally/team.md` is a committed artifact edited by one
agent, whereas a board row can be updated by two writers without either losing the other. Every
mutation presents the `revision` it read and a stale value is refused with
`TEAM_TASK_STALE_REVISION` instead of overwriting; `dependsOn` blocks a claim until its rows are
`complete` (`TEAM_TASK_BLOCKED`); only the holder may release or complete a row
(`TEAM_TASK_OWNED`); ids are never recycled, so a stale id is detectably stale. Advertised only to a
task root. `writeScopes` is stored but not enforced — the Phase D claim path is what enforces a path.

`subagent` takes `context: "fresh" | "fork" | "seed"`. `fork` renders the parent's completed turns
into the child's first message (a copy). `seed` reaches the same turns without copying them: the
child stores `metadata.seed = {from, seq}` and `history::load` prepends that prefix, so the child's
store holds only its own turns. The prefix is a snapshot — a parent turn written after the spawn is
not inherited — and a compaction at the head of the child's own history retires it, since the
summary already covers those turns. A broken pointer (missing parent, malformed metadata, a
self-reference) degrades to a fresh child rather than failing the turn.

## Sessions and storage

- One SQLite database per machine: `~/.local/share/rally/rally.db`.
- `rally session export` / `rally session import <file|url>` move a session as JSON.
- `v1_import.rs` migrates an older rally v1 database in place, resumably.
- Everything is scoped to a project directory; the TUI's session list is per project.

## Agents and CLIs on the machine

`crates/rally/src/commands/connect.rs` knows the agent CLIs
(`KNOWN = ["opencode", "codex", "claude", "rally"]`) and resolves them with `which`,
so each device advertises what it can actually run to the other devices in the relay.

Claude Code transcripts are read through the plugin host
(`crates/rally-core/src/claude_agent/`), which is a read of that tool's own files for
display — never a write.

## Connect: many machines, one list

`crates/rally-connect/` — **relay, never SSH.**

- Devices register with an X25519 identity and appear in one list, even across
  different GitHub accounts on different machines (multi-account:
  `--account`, `RALLY_CONNECT_ACCOUNT`).
- `rally connect setup | devices | launch | poll | share` and `rally relay`.
- `rally login` lists relay devices; picking one runs the TUI against that machine's
  `rally serve`.
- File sharing is one-way encrypted frames through the relay (`sync.rs`, `receive.rs`),
  landing in `~/.local/share/rally/share/<project>`.

### The control plane: a driver carries its config for one turn

Driving a chat on another machine means the turn runs **there**, resolving against
**that** machine's config. The peer usually has neither the driver's key nor the
model the driver picked, so each prompt is preceded by a `chat.turn` offer
(`ChatOp::TurnConfig`) over the relay, sealed to the peer's X25519 key:

- **credential** — the driver's key for the provider, used for that turn only;
- **provider definition** — only for a provider the peer lacks, and only *adds* it
  (never redefines one the peer already has), as a turn-local catalog overlay;
- **model** — the picker's choice, *including its variant*, which outranks the
  peer's session row for that turn.

The offer is single-use (`rally_core::turn_config`: `install` → `begin_turn` →
`turn_credentials`/`turn_providers`/`turn_model`, dropped when the turn ends) and
expires, so an offer that misses its turn cannot leak into a later one. A model the
peer cannot resolve is refused as *Model unavailable* rather than substituted — a
remote chat's pick is never written to the peer's session row, so substituting
would silently answer with a model the caller never chose. `fleet.accept_turn_config`
and `fleet.trusted_devices` gate it on the peer (`rally connect config grant|revoke|list`).

## Known gaps (wanted, not built)

1. **No startup check for missing CLIs.** A device advertises its CLIs to the relay,
   but rally does not tell *you* when `opencode`, `codex` or `claude` is missing on the
   machine you are on. Wanted: a startup notice — especially on servers — saying which
   agent CLI is absent and how to install it.
2. **No importer for other CLIs' chats.** Only rally's own session JSON and its own v1
   database import today. Wanted: import Codex sessions and Claude Code transcripts
   into rally sessions so history follows you in.
3. **No importer for upstream's provider config.** If `~/.config/opencode/opencode.json`
   already declares providers and keys, rally does not read it; you re-add them through
   `/connect`. Wanted: an explicit, opt-in "import providers from upstream's config"
   that reads that file once — still without touching its data directory.

## Repo

https://github.com/0xSSfL/rally (private).
