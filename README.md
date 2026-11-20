# rally

**One fast app for all your coding agents.**

Rally gathers every coding CLI you use — OpenCode, Codex, Claude Code, or any
custom one — into a single, tmux-like terminal UI. Sessions run in panes on
your machine or on any SSH server you have (it reads `~/.ssh/config`), and
"API" sessions chat with OpenAI-compatible endpoints right inside the app.

See `PHASES.md` for the phase log: what's built, what's next, and how to
continue.

It's written in Rust (ratatui + portable-pty), starts in well under a second,
and works entirely with your existing tools and config files.

```
┌──────────────┬───────────────────────────────┐
│ rally        │ session: opencode  local     │
│ ● Claude     │                               │
│ ● Codex      │ Ask anything…                 │
│ ● OpenCode   │                               │
│ ✗ MyEditor   │ ─────────────────────────────│
│ ctrl+n new   │ Ask anything… (stale)         │
│ ctrl+w close │                               │
└──────────────┴───────────────────────────────┘
```

## Features

- **All agents in one app.** Built-in providers for `opencode`, `codex` and
  `claude`. Any CLI on your box can join: add it to `providers.json` with its
  `command` (and `env` vars), or as an API provider.
- **One model picker for every agent.** Models are discovered from each CLI
  (`opencode models`, cached for 5 minutes with stale-while-revalidate); `ctrl+p`
  shows them all in one list, `Default` means "use the CLI's configured model",
  and a chosen model is applied per chat without editing your config files.
- **Chats panel.** Rally detects opencode chats on your machine and on every
  SSH server it connects to (`opencode session list --format json`). New
  chats are added automatically; switch between them with `tab`.
- **Local + remote sessions.** Machines come from `~/.ssh/config` (hosts like
  `scrap`, `zsync`, `AI`...). When you pick a machine for a session, the agent
  runs there: rally spawns `ssh` and the provider's command in a login shell
  (`bash -lc`), so the server's `~/.profile` PATH applies — agents installed
  in `~/.local/bin`, `~/.opencode/bin`, etc. are found.
- **Remote API sessions.** Your OpenAI-compatible agents run on your servers:
  rally spawns `ssh <host> rally api-relay ...` (rally must be installed on
  the machine; the key env var must exist there).
- **API agents, natively.** Providers of type `api` chat via OpenAI-compatible
  `/chat/completions` with SSE streaming — same shape of config as opencode.
- **tmux-like navigation.** Tab cycles focus between sessions, typing goes to
  the focused CLI pane, `ctrl+r` renames the focused session, `ctrl+w` closes
  it. Quit with `ctrl+q` (or `q` when nothing is focused); rally kills running
  sessions on exit.

## Startup

Rally opens with your `0xSSfL` logo banner and an **environment checker**: it
checks every machine in `~/.ssh/config` (plus local) and shows only the ones
that are reachable, with the agents installed on each. Pick an environment
(e.g. `scraping`, `vocallremote-dev`), then pick a provider available there
(`opencode`, `codex`, …) — rally then shows that provider's chats.

## Keys

| Key | Action |
| --- | --- |
| `tab` / `shift+tab` | cycle focus between sessions |
| `pgup` / `pgdn` | scroll the focused CLI pane up/down into scrollback |
| typing | goes to the focused coding CLI (returns to live view) |
| `ctrl+r` | rename the focused session |
| `ctrl+s` | switch server — filter sessions/chats to one machine |
| `ctrl+p` | pick a model/provider for the focused chat (one list for all agents) |
| `ctrl+w` | close the focused session |
| `ctrl+n` | new session: machine → agent → model → cwd |
| `ctrl+q` | quit rally (kills running sessions) |

## Configuration (`~/.config/rally/`)

```
rally/
├── providers.json   # providers: cli + api (auto-written if missing)
├── machines.json    # extra machines (optional)
└── rally.json       # session list (written when you create/close)
```

### `providers.json` — add agents or API providers

```json
{
  "providers": [
    {
      "id": "gpt",
      "name": "GPT-5",
      "type": "api",
      "api": {
        "base_url": "https://api.openai.com/v1",
        "api_key_env": "OPENAI_API_KEY",
        "model": "gpt-5"
      }
    },
    {
      "id": "my-editor",
      "name": "My Editor CLI",
      "type": "cli",
      "command": ["my-agent", "--port", "8080"],
      "env": ["MY_AGENT_TOKEN"]
    }
  ]
}
```

API providers read the key from the environment variable you name
(`api_key_env`), just like opencode providers. Put your key in your shell's
env or `~/.config/rally/env` — rally itself never stores secrets.

### `machines.json` — extra SSH machines

```json
{
  "machines": [
    {
      "id": "home-lab",
      "name": "Home Lab",
      "ssh": { "host": "192.168.1.50", "port": 22, "user": null }
    }
  ]
}
```

Machines from `~/.ssh/config` (e.g. `scrap`, `zsync`, `AI`) are auto-discovered.

## CLI

```
rally              start the TUI
rally --list       list sessions
rally --providers  list providers
rally --machines   list machines
rally --version
```

## Build & test

```
cargo build --release   # ./target/release/rally
cargo test              # unit + integration tests
```

## Architecture

- `src/app.rs` — state: sessions, focus, wizard, key handling
- `src/pty_session.rs` — spawn CLIs in a real pty (local or over ssh),
  with a vt100 emulator for the screen (live render + scrollback)
- `src/api.rs` — OpenAI-compatible chat backend (SSE streaming)
- `src/ssh_config.rs` — parse `~/.ssh/config`
- `src/ui.rs` — sidebar, main pane, status bar, new-session wizard
- `src/config.rs` — load/save `~/.config/rally/*.json`

Tests: `tests/` covers ssh config parsing, config roundtrips, pty spawn +
emulation, session lifecycle, and the api parser.
