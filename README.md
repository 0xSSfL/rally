<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/logo/rally-wordmark-dark.svg">
    <img alt="rally" src="docs/assets/logo/rally-wordmark.svg" width="220">
  </picture>
</p>

<h3 align="center">A fast Rust coding agent for your terminal, desktop, phone, and fleet.</h3>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#desktop-gui">Desktop GUI</a> ·
  <a href="#terminal-ui">Terminal UI</a> ·
  <a href="#web-search">Web search</a> ·
  <a href="#scheduler">Scheduler</a> ·
  <a href="#phone">Phone</a> ·
  <a href="docs/USAGE.md">Docs</a> ·
  <a href="https://github.com/0xSSfL/rally/releases">Releases</a>
</p>

![Rally desktop GUI in dark mode (demo data, mock API): a subagent working in the thread and in the left panel](docs/assets/readme/gui-dark.png)

<sub>Demo screenshot: the real GUI in browser mode against a mock API with
generic demo data — not a live session.</sub>

Rally is an AI coding agent written in Rust. It has its own CLI, terminal UI,
desktop GUI, phone web app, HTTP API, and agent loop — all talking to the same
local server, so a session started in one place can be continued in another.

It works with the providers you already use: ChatGPT/Codex, Claude, Zen,
GitHub Copilot, cloud credentials, local runtimes, and any OpenAI-compatible
endpoint you declare. Switch models per session, or let one model dispatch
another provider's model as a subagent.

## What you get

- **Fast, small, native** — one self-contained Rust binary; measured faster and
  far lighter than the reference implementation ([numbers](#speed-and-size)).
- **Desktop GUI** — collapsed tool groups (red when one failed), inline
  subagents you can also click in the left panel while they work or after
  they finish, team board, a keyboard terminal multiplexer, an agent-driven
  browser, changes, worktrees, and local voice dictation.
- **Terminal UI** — the full agent in your terminal: chats on top,
  environments pinned to the bottom, split terminal panes, a fleet rail for
  your other machines, and a leader-key keymap.
- **Web search with no setup** — automatic keyless fallback across five
  built-in providers, deduplicated, reranked, and token-capped.
- **Scheduler** — cron, interval, and one-off automations in
  Settings → Scheduler, and the agent can create and manage them too.
- **Everything on by default** — no experimental toggles page; shipped
  functions are active, with advanced-config opt-out only.
- **Phone control** — pair your phone by QR code and prompt, watch, stop, and
  approve work from anywhere; no VPN needed for remote pairing.
- **Every provider, many accounts** — browse the full service catalog, add
  Account 1, Account 2, … per provider, and pick exactly which models each
  account exposes.
- **Sandboxed agents** — bubblewrap jail per agent, on by default:
  workspace-only writes, secrets and home hidden, network allowlist with
  approval cards.
- **Your machines as a fleet** — connect other computers through a relay that
  only ever sees encrypted frames; tasks and files travel without SSH.
- **Darija / Arabic RTL** — right-to-left text renders correctly in the GUI,
  with code, paths, and numbers kept in order; voice dictation runs locally
  (honestly weak on Darija today — see [Voice](#voice)).

## Install

> [!IMPORTANT]
> Rally is pre-release (Linux only for now). Packaged releases are on
> [GitHub Releases](https://github.com/0xSSfL/rally/releases): the installer
> below fetches the latest, `rally upgrade` updates the CLI, and the desktop
> app checks for updates itself (Settings → Updates). Building from source
> also works.

### Build from source (today)

```sh
git clone https://github.com/0xSSfL/rally.git && cd rally
cargo build --release -p rally        # Rust 1.88+ and a C compiler
./target/release/rally --version
```

The native voice engine (whisper.cpp) is on by default and needs CMake and
libclang at build time. Without it, dictation still works through the Python
compatibility backend:

```sh
cargo build --release -p rally --no-default-features
```

Put `target/release/rally` somewhere on your `PATH` (for example
`~/.local/bin/rally`) to use the commands below as written. Full details:
**[docs/BUILDING.md](docs/BUILDING.md)** and
**[docs/INSTALL.md](docs/INSTALL.md)**.

### Desktop GUI (from source)

The desktop app is a second frontend next to the TUI; both share sessions
through the same server.

```sh
rally serve                      # backend, from your workspace root
cd crates/rally-desktop
npm install
npm run tauri dev                # desktop app against the running server
```

GUI details: **[crates/rally-desktop/README.md](crates/rally-desktop/README.md)**.

## Quick start

```sh
rally auth login                            # sign in to a provider (or /connect in the TUI)
rally                                       # open the terminal UI
rally run "explain this repo"               # one-shot run, prints the answer
rally run "fix the failing test" -m provider/model
rally serve                                 # HTTP API + web UI in the foreground
rally pair                                  # pair your phone (same Wi-Fi)
rally pair --remote                         # pair your phone from anywhere
rally --help
```

The TUI starts a background server that keeps running after you quit, so later
runs — and the GUI and phone — connect instantly. Manage it with
`rally service status|stop|restart`, or run `rally --standalone` to skip it.
More in **[docs/USAGE.md](docs/USAGE.md)**.

## Functions: always on

Rally working functions are **always on**. There is no Features/Functions
settings page and no activate/deactivate toggles: if it is in the table below,
it is already active. Opting out is advanced config only.

| Function | Default | Notes |
|---|---|---|
| Todo list (`todo`) | on | The agent's `todowrite` list in the sidebar |
| Scheduler / automations (`automations`) | on | Available in every project; no per-project enable step. Creating an automation is still your action |
| Artifacts (`artifacts`) | on | Artifact providers for generated files |
| Media blobs (`media_blob`) | on | Deduplicated media storage; older inline media still reads back |
| Console watches (`console_watches`) | on | Inert until you sign in to Console and configure a watch |
| MCP events (`mcp_events`) | on | Inert unless an MCP server offers events |
| MCP skills (`mcp_skills`) | on | MCP servers that publish skills expose them instead of plain instructions |
| Image generation (`image_generate`) | on | Inline image generation in the GUI |
| Sandbox (`sandbox`) | on | Bubblewrap jail for agent shells on Linux; see [Sandbox](#sandbox) for the missing-bubblewrap warning |
| Voice dictation | on | `Ctrl+D` in the TUI prompt, mic key shown in the footer; model download is explicit (below) |
| Web search | on | Automatic, no setup or consent form; see [Web search](#web-search) |
| Read-aloud (text-to-speech) | on | A read-aloud button on replies, using your system's speech voice; opt out in Settings → Voice |
| Notifications and sounds | on | `attention.notifications` / `attention.sound` |
| Permission risk notes, tool-output compression, repomap | on | Advisory/context-saving helpers; each has its own `=0` opt-out |

**Advanced-config opt-out only.** Set `"features": { "<key>": false }` in `rally.json` (for
example `"features": { "automations": false }`), or pass
`RALLY_FLAGS=-automations` in the environment. The old
`experimental.<key>` spelling is still read as a legacy alias, below the new
key. Voice dictation opts out with `"voice": { "enabled": false }` or the
Dictation row in `/voice`.

**Honest exceptions** — these are not silently on, and rally does not pretend
otherwise:

| Exception | Why |
|---|---|
| `video_generate`, `full_codemode` | Unfinished: no shipped consumer yet, so there is nothing to turn on |
| `subagent_claim_enforce` | Safety: hard-failing a parallel agent's edit mid-rewrite is worse than the default warning |
| Peer secret acceptance | Silence is not consent: another machine's secrets are accepted only by explicit grant |
| Provider warming (keep-alive) | Spends provider quota/tokens, so it stays explicit or budget-capped |
| Live voice conversation | Not built yet. Dictation (speech-to-text) and system-voice read-aloud ship today; live conversation will be on by default when it lands |
| Browser agent control | Consent, not a feature toggle: the agent drives the visible GUI browser only after you explicitly enable it in the browser pane (default off, remembered); opening the pane is not consent, and incognito never attaches |
| Voice model download | Dictation is on, but a model file is fetched only after you confirm its download size and RAM — in Settings/`/voice`, or `rally voice download <model>`. With no model installed, rally says so and points at that install route; nothing downloads automatically |

## Desktop GUI

![Live tool cards and a subagent going from working to done](docs/assets/readme/gui-demo.gif)

Tool calls stream in place, interleaved with the reply, updating without a
reload. Consecutive calls collapse behind one summary line
(`+ 1 command · 1 read · 1 search · 1 thought`); if one of them failed, the
whole collapsed row turns red, so a failure is never hidden inside a group.
A dispatched subagent is a card in the thread — status, elapsed, prompt,
link to its own thread — and its verdict lands back in the conversation.
Subagents also live in the **left panel** under their parent chat, with a
live summary (`1 subagent · 1 working`): click one while it works to watch
its partial transcript, or after it finishes to read its full work, with a
banner and a link back to the parent. Your own messages have
**edit · share · copy** actions below the bubble; editing forks the thread
and sends from the fork, never rewriting the original.

| | |
|---|---|
| ![Rally GUI in light mode](docs/assets/readme/gui-light.png)<br>**Dark and light** — both themes, contrast-checked (the hero above in dark, this thread in light). | ![Team board with tasks, claims, a review, and worktrees](docs/assets/readme/team.png)<br>**Team board** — tasks, claims, reviews, and worktrees for a multi-agent run, live. |
| ![Terminal multiplexer with split panes and tabs](docs/assets/readme/terminal.png)<br>**Terminal multiplexer** — real PTYs in the dock: tabs, split panes, `Ctrl+J` chat ⇄ terminal, focus decides copy. | ![Provider catalog](docs/assets/readme/providers.png)<br>**Providers & accounts** — full catalog, Account 1/2 per service, model picker per account. |
| ![Appearance settings with theme orbs](docs/assets/readme/appearance.png)<br>**Appearance** — five theme families as orbs, accent circles, contrast/glass/animation sliders, theme editor, safe custom CSS. | ![Voice model catalog: six installable Whisper models and six benchmark candidates](docs/assets/readme/voice.png)<br>**Voice models** — six installable local Whisper models with size, RAM, language and licence, plus six benchmark candidates (Parakeet, Nemotron, Qwen3-ASR, wav2vec2-Darija, Kokoro, Piper), none installable yet. |

Also in the GUI: attachments (paste, drag, `@` files/agents/skills, `$`
skills), selection Ask/Copy/Quote, image generation with inline preview,
worktree create/merge/cleanup, per-turn changes with fork/rewind,
quota-aware model picker, `Ctrl+K` search (skills and plugins are indexed
too), and remappable shortcuts. **Settings → Skills** and
**Settings → Plugins** browse what is installed (source, path, version,
active/failed), install skills from a local folder or discovery URL and
plugins from npm or a local path, and enable/disable via deny policies —
with explicit warnings that skills steer the agent and plugins run code
with your privileges, which is why there is no one-click marketplace.

**Browser, driven by the agent.** The browser panel has profiles and
downloads, and — only after you explicitly enable it in the pane — the
agent can drive the visible browser: snapshot with compact refs, click,
fill, hover, scroll, select, screenshot, console and network views, and
`browser_inspect` for computed-style checks. It is consent-gated (default
off), incognito never attaches, password and token values are scrubbed
from snapshots and never returned, and operations the WebKit guest cannot
do honestly (code evaluation, tracing, profiling) fail as typed
`unsupported` instead of being faked.

**Appearance** (Settings → Appearance) is a theme system, not just
dark/light: five families (Rally, Cobalt, Sage, Violet, Sand), each pairing
a light and dark palette behind a gradient orb, accent circles,
contrast/glass/panel-animation sliders, a theme editor with JSON
export/import, and a safe custom-CSS editor that only accepts allowlisted
colour/radius/font variables and reports every rejected line.

## Terminal UI

![Rally terminal UI](docs/assets/readme/tui.png)

![Rally TUI demo](docs/assets/readme/tui-demo.gif)

The TUI is the original Rally surface: streaming tool output, permission
prompts, model and effort pickers, and a terminal pane. Shown here in the
left-panel layout — a vertical session rail on the left only (no top tab
strip, no right sidebar); enable it in `cli.json` with
`"tabs": { "mode": "on", "layout": "vertical" }` and
`"session": { "sidebar": "hide" }`.
Chats sit on top with a state rollup (blocked > done > working > idle) and
environments are pinned to the bottom of the rail; the rail
also shows every connected machine with its open chats. The right dock is a
real terminal multiplexer: nested side-by-side and stacked splits, each
pane a live PTY, `<leader>d` / `<leader>shift+d` to split,
`<leader>]` / `<leader>[` to cycle panes, `<leader>left` / `<leader>right`
between chat and terminal — ordinary shell keys are never stolen, and copy
follows focus: in the terminal you copy the terminal, in the chat you copy
the chat. The GUI drawer mirrors this with `Ctrl+J` (chat ⇄ terminal),
`Ctrl+Shift+T` new tab, `Ctrl+Shift+D` / `Ctrl+Shift+E` splits, and
`Ctrl+Alt+arrows` to cycle panes. Voice
dictation is on by default: `Ctrl+D` in the prompt (the footer shows the mic
key while idle), no enable flag needed; transcripts land in your draft for
review before anything is sent. The first use needs a speech model — rally
tells you none is installed and points at `/voice` (Settings) or
`rally voice download base`; the download asks first, showing its size and
RAM, and nothing is fetched automatically.

| Key | Action |
|---|---|
| `Ctrl+Space` then `n` / `l` / `o` | New session / list sessions / recent sessions & projects |
| `Ctrl+Space` then `m` | Model picker |
| `Ctrl+Space` then `t` | Terminal pane |
| `Ctrl+Space` then `e` | Environment (machine) picker |
| `Ctrl+Space` then `?` | Help — every binding, searchable |
| `Ctrl+D` | Voice dictation start/finish (`Esc` cancels) |
| `Ctrl+1…9` | Jump to session tab |

Full keymap: **[docs/KEYMAP.md](docs/KEYMAP.md)**. GUI shortcuts include
`Ctrl+K` search, `Ctrl+F` find in conversation, and terminal-tab switching
with `Ctrl+PageUp`/`Ctrl+PageDown` and `Alt+1…9`. Shortcuts are
remappable in Settings → Keybindings; the terminal-multiplexer chords are
fixed and surface-owned, and are listed there too.

## Web search

Web search works out of the box — no API key, no setup, no consent form.
With nothing configured, a query runs automatically over the five built-in
providers: any you have keyed first, then the keyless chain
**Parallel → Exa → Tavily → TinyFish → Firecrawl**, falling back on
rate limits, timeouts, auth/quota failures, and even empty results, with
per-provider cooldowns so a hanging provider is not retried every query.
Pinning a provider in Settings makes it a preference tried first, not a
single point of failure; naming one explicitly in a call is exact.
Plugin/Console search providers are a privacy boundary: they never join
automatic search and run only when you pin, name, or allowlist them.
`research.fallback.enabled: false` turns fallback off.

Results are shaped for the model's token budget, not dumped raw:
canonical-URL/title/content deduplication, reranking by query relevance,
official/docs authority and recency when asked, at most two results per
domain, six results by default with snippets trimmed to query-relevant
sentences, and a 15-minute exact-query cache so repeats spend no provider
attempt. `webfetch` inlines at most 16 KB with a manifest and targeted
passage recovery instead of flooding the context. If search is disabled or
every provider fails, the tool says so plainly and tells the model not to
retry or invent citations. An optional API key in Settings can raise a
provider's limits, but it is never required to start.

## Scheduler

![Scheduler in Settings: automations with next and last runs](docs/assets/readme/scheduler.png)

Automations live in **Settings → Scheduler**: cron, interval, and one-off
triggers in each schedule's own time zone, with next run, last run and
output, run count, expiry, history, pause/resume, edit, delete, and
run-now (which fires once without moving the schedule). Actions are a
prompt to a session or subagent, a shell command, or a Code Mode program;
shell and code actions still ask for approval in the owner session when
created or edited, exactly like a tool call. The agent manages schedules
from a session too — `automation_create`, `automation_list`,
`automation_update`, `automation_pause`, `automation_resume`,
`automation_delete`, and `automation_run` — project-scoped, and forbidden from
managing itself unattended inside an automation. Creating a schedule is
always an explicit action; nothing is scheduled behind your back.

## Voice

Dictation is local Whisper, on by default, and audio is not uploaded for
transcription. **Settings → Voice** is a model catalog: six installable
whisper.cpp models (`tiny`, `base`, `small-q5`, `small`, `medium-q5`,
`turbo-q5`) with search, language filters (English / Français / Arabic /
Darija), exact download size, RAM, licence, speed/quality guidance, and
Recommended badges — `base` is the small default, `small-q5` the fast
balanced pick, `turbo-q5` the Arabic/French quality pick. Downloads are
explicit consent only: rally shows the size and RAM first and never
fetches a model automatically. Compare installed models on your own
recording before trusting one:

```sh
rally voice list                 # catalog, sizes, RAM, licences
rally voice download small-q5    # asks first, showing size and RAM
rally voice bench darija.wav --language ar
```

`rally voice bench` transcribes the same WAV with every installed model
and reports elapsed time, real-time factor, and the transcript.

> [!WARNING]
> **Darija honesty:** stock Whisper has no Darija mode. Darija speech is
> transcribed as Arabic (`ar`), quality is weak and unvalidated in rally,
> and no catalog entry claims Darija support. The six benchmark candidates
> that might do better (Parakeet, Nemotron, Qwen3-ASR, a Darija wav2vec2
> experiment, and Kokoro/Piper for speech) are listed on a benchmark track
> with no Install buttons until they pass a pinned-file, licence, and
> local-benchmark gate. Read-aloud
> uses your system's speech voice today; live voice conversation is not
> built yet.

## Phone

<p>
  <img alt="Rally phone app: sessions and approvals" src="docs/assets/readme/mobile.png" width="260">
  <img alt="Rally phone app: a thread" src="docs/assets/readme/mobile-thread.png" width="260">
</p>

Your PC stays the brain — providers, keys, and sessions never move to the
phone. Pair once and the phone becomes a remote control: sessions, threads,
send, stop, new session, and approval cards, live.

```sh
rally pair            # same Wi-Fi: scan the QR code
rally pair --remote   # anywhere: encrypted tunnel, no VPN, no open port
```

Then **Add to Home Screen** on Android to install it like an app. Pairing
codes are single-use and expire in five minutes. Honest limits today: no
closed-app push notifications yet, and plain-HTTP LAN pairing is not an
installable app context — remote pairing (HTTPS) is.

## Providers and accounts

**Settings → Models → Add** opens the full service catalog. Pick a service,
name the account (**Account 1**, **Account 2**, …), paste its API key (and a
base URL for custom OpenAI-compatible endpoints), test the connection, and
choose which models that account exposes. Each account keeps its own
credential, models, and routing — choosing a model chooses the account.
Keys are stored server-side and never shown again. ChatGPT/Codex, Claude,
and Zen connect by sign-in under **Settings → Providers** instead of pasted
keys. Local runtimes (Ollama, LM Studio) work through the custom endpoint
form.

## Sandbox

![Sandbox denial card asking to allow a blocked host](docs/assets/readme/sandbox.png)

Agents run in a bubblewrap jail, **on by default** on Linux: each agent and
subagent gets its own sandbox bound to its session
and worktree, with workspace-only writes; your home, SSH keys, provider
auth, and vaults are not mounted; environment secrets are scrubbed; and
network goes through an allowlist proxy. A blocked host fails instantly and
queues an approval card — **Allow once + retry**, **Always + retry**, or
**Deny** — scoped to that session and host, so approving one agent grants
another nothing. A cloned repo's config can only tighten the policy, never
loosen it, until you trust the workspace: project `rally.json` / `.opencode`
definitions that execute or loosen — local MCP commands, plugins,
formatter/LSP commands, `shell`, provider definitions, permission `allow`
rules, `sandbox: false` — are held back, while tightening settings (ask/deny
rules, a stricter jail) are honoured. Interactive runs prompt once;
`rally trust status|grant|revoke` manages the decision, which is stored in
Rally's own config directory keyed by workspace path and a hash of the
approved definitions, so editing an approved command re-prompts. Headless
runs never prompt and stay untrusted (`RALLY_WORKSPACE_TRUST=1` is the
explicit CI opt-in). Your own terminal tabs are never sandboxed. Linux only.

> [!WARNING]
> The jail needs **bubblewrap** (`bwrap`) installed. If it is missing, rally
> warns loudly that agent shells are not jailed instead of silently
> pretending they are — install bubblewrap to get the sandbox, set
> `"features": { "sandbox": true }` to refuse unsandboxed commands instead
> of falling back (explicit opt-in stays fail-closed), or opt out with
> `"features": { "sandbox": false }` (or `RALLY_FLAGS=-sandbox`). Network access from inside
> the jail still goes through the allowlist approval cards above; approving
> a host is always your decision.

## Environments and fleet

One machine is the control place — config, providers, credentials, long-term
memory — and other machines are hands: workspace files, sessions, execution.
Rally connects them through a self-hosted relay without a VPN or open port:

```sh
rally relay                                  # on any machine you can reach
rally connect setup --relay http://relay:7788 --name scraper
rally connect devices                        # who is online, which agents they have
rally connect share scraper                  # send this project through the relay
```

Tasks travel as X25519 + AES-256-GCM sealed frames, so the relay only ever
sees ciphertext. The model is documented in
**[docs/ENVIRONMENTS.md](docs/ENVIRONMENTS.md)**.

## Speed and size

Linux x86_64, the official upstream 2.2.7 release binary and a Rally release
build, same mock model and isolated folders; medians of 9 runs (5 server
starts), measured 2026-11-17:

| Measure | upstream 2.2.7 | rally |
|---|---:|---:|
| `run` with one tool call | 1.92 s | **0.73 s** |
| Server ready after start | 284 ms | **50 ms** |
| Idle server memory | 147 MB | **29 MB** |
| Peak memory during `run` | 313 MB | **228 MB** |
| Binary size (web UI included) | 259 MB | **103 MB** |

Rally tracks upstream **2.3.1** and is compared against it side by side:
274 of 280 scenarios produce identical output, the rest differ only by
renames and timing races. Details:
**[docs/COMPATIBILITY.md](docs/COMPATIBILITY.md)**.

Rally owns its data: config and sessions live under the XDG `rally` folders
(`~/.config/rally/`, `~/.local/share/rally/`), and it never opens, migrates,
or writes another tool's storage. An upstream-format config is accepted as a
read-only fallback so existing setups keep working.

## Documentation

| Guide | What's in it |
|---|---|
| [Using rally](docs/USAGE.md) | Commands, background service, sandbox, environment variables, troubleshooting |
| [Install and upgrade](docs/INSTALL.md) | Installer, release files, manual install, `rally upgrade` |
| [Desktop GUI](crates/rally-desktop/README.md) | Running and building the Tauri app |
| [Machines and the fleet](docs/ENVIRONMENTS.md) | Environments, relay, account groups, fleet rail |
| [Keymap](docs/KEYMAP.md) | TUI leader keymap and message navigation |
| [Compatibility](docs/COMPATIBILITY.md) | What matches upstream, what differs, how it's compared |
| [Building and contributing](docs/BUILDING.md) | Building, web UI, testing, releases, repository layout |

## Contributing

Issues and small, focused fixes are welcome. For anything larger, open an
issue first so the design can be agreed before code is written. Every change ships with tests; see
**[CONTRIBUTING.md](CONTRIBUTING.md)** for how to contribute,
**[AGENTS.md](AGENTS.md)** for the workflow rules, and
**[docs/BUILDING.md](docs/BUILDING.md)** for build and test commands.
Found a security problem? Report it privately — see
**[SECURITY.md](SECURITY.md)**.

## Licence

Rally is licensed under the [MIT License](LICENSE). Bundled third-party
material is listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

<sub>Screenshots use demo data (browser-mode GUI against a mock API with
real wire shapes); native desktop, microphone, and browser-guest behaviour
are validated on native hardware.</sub>
