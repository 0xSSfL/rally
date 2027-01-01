# rally

Use this guide as the starting point for work involving rally itself. rally is a
fast terminal AI coding agent written in Rust, with its own CLI, TUI, HTTP API
and agent loop. It is measured for compatibility against an upstream
implementation, compared side by side, but it is not a wrapper around another
agent: it has its own sessions, its own database and its own config, and it
drives every provider you have access to.

Full documentation is in this repository under `docs/`. This overview is only an
index of core concepts. Before answering a question about a topic below, read
the document named in that section and use it as the source of truth. Start from
`README.md`'s documentation table when you need to find the right page.
`AGENTS.md` records the workflow rules and `docs/` the user and developer guides.

## Version policy

Answer for the current checkout. rally tracks upstream **2.3.1** and reports
that version wherever it has to look like upstream, but `rally --version` prints
rally's own version first (`rally v0.2.2+<commit> (opencode 2.3.1)`).
`docs/COMPATIBILITY.md` is the source of truth for what matches upstream, what
differs and what is missing — read it before claiming a feature exists.

Do not answer from another product's documentation. rally's docs are in this
repository, and where they are silent, read the code. `docs/` holds the
behavioural specifications the port was built from, and each crate has a
`README.md` with its API and its known differences.

## [Install and upgrade](../../docs/INSTALL.md)

```sh
curl -fsSL https://raw.githubusercontent.com/0xSSfL/rally/main/scripts/install.sh | bash
rally upgrade            # the latest release
rally upgrade 0.2.0      # a given release, also an older one
rally uninstall          # keeps session data, configuration and state
```

The install script installs `~/.local/bin/rally` with no root needed, verifies
the download against the release's `SHA256SUMS` and restarts the background
service if rally was already installed. `rally upgrade` installs only from
rally's own GitHub releases; `--method` is accepted for upstream compatibility
and ignored. `docs/INSTALL.md` lists the release files and platform support;
`docs/BUILDING.md` covers building from source.

## [CLI](../../docs/USAGE.md)

For the command surface, read `docs/USAGE.md`. Its command table is the index,
`rally --help` prints the same tree, and every command accepts `--wizard` to be
built interactively.

```sh
rally                                       # the TUI
rally --standalone                          # the TUI with a private server
rally run "explain this repo" -m provider/model
rally mini                                  # the minimal interactive interface
rally serve                                 # the HTTP API and web UI in the foreground
rally models                                # every available model
rally usage                                 # recorded usage and quotas
```

- `rally run` is one run without the TUI. It reads extra prompt text from stdin
  when stdin is not a terminal, so pass `</dev/null` in scripts. It takes
  `--model`, `--agent`, `--worktree`, `--file`, `--title`, `--archived`,
  `--format json` and the session flags.
- `rally mini` is the minimal frontend: same server, a much smaller interface,
  with `--continue`, `--session`, `--fork`, `--model` and `--agent`.
- `rally` starts the background server if it is not running and connects to it
  otherwise; `--server URL` targets a specific server instead.

CLI and TUI preferences — themes, keybinds, the router, notifications — live in
`~/.config/rally/cli.json`, separate from the provider and project
configuration; do not put them in `rally.json`. `docs/KEYMAP.md` documents the
`ctrl+x` leader keymap, and `ctrl+x ?` in the TUI lists every binding and is the
source of truth.

## [Signing in to providers](../../docs/USAGE.md#several-accounts-on-one-provider)

```sh
rally auth login                            # sign in to a provider
rally auth login anthropic --label work     # a named account
rally auth list                             # integrations and every stored account
rally auth switch anthropic work            # choose the active account
rally auth logout anthropic work
```

In the TUI, `/connect` opens the same integration dialog: API key, browser
OAuth, device code, pasted code, external credential source or login command,
plus an "Add account" row for several accounts on one provider. Switching
accounts is **per integration, not per session**: the active account applies to
every session using that provider. `rally auth export` / `auth import` carry all
accounts, labels included.

## [The background service](../../docs/USAGE.md#the-background-service)

rally uses a client-server architecture: the TUI connects to a background
server that owns sessions, configuration, plugins, permissions and tool
execution, and that keeps running after you quit.

```sh
rally service status
rally service restart
rally service stop
rally service set disabled true    # every rally then behaves like --standalone
```

The service listens on port **18107** (28894 on Windows). It deliberately does
not use upstream's 49374, so a running upstream does not block rally. Restart it
after replacing the binary; do not restart it just to apply configuration,
because config changes reload live.

## [Sessions and storage](../../docs/USAGE.md)

```sh
rally session list
rally session export [session]              # JSON, --sanitize to redact
rally session import <file|url>
rally session delete <sessionID>
rally session import-app [opencode|codex|claude]
```

Everything is scoped to a project directory and the TUI's session list is per
project. Sessions, messages and credentials live in one SQLite database per
machine: `~/.local/share/rally/rally.db`. `rally session import-app` reads
another coding app's history — a read of that tool's own files, never a write.

## [Configuration](../../docs/USAGE.md#where-providers-and-models-are-configured)

rally owns `~/.config/rally/rally.json` (or `rally.jsonc`). It is the first place
rally reads providers and models from and **the only config file it writes to**.
The format is the upstream JSONC config format:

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

- `opencode.json` / `opencode.jsonc` — global, in project directories and inside
  `.opencode/` — are read as **read-only fallbacks**, so an upstream-format
  config keeps working. rally never writes back to them.
- Within a directory `.jsonc` outranks `.json`, a project file outranks the
  global one, and `rally.json` outranks `opencode.json`.
- `.opencode/` is rally's own project-level config directory.
- `{env:VAR}` and `{file:path}` substitution works in config text.
- Config changes apply without a restart: rally watches config files and
  reloads agents, commands, skills, MCP servers and plugins. `/reload` forces a
  full reload.

Do not guess field names or shapes. Read `crates/rally-config/src/schema.rs` or
the config documentation in `docs/`, and preserve unrelated settings and
comments when editing an existing file.

## Agents, commands and skills

- **Agents** are Markdown with YAML frontmatter, discovered from
  `{agent,agents}/**/*.md` (recursive) and `{mode,modes}/*.md` (top level only)
  in each config root — `~/.config/rally/agent/*.md` globally, or
  `.opencode/agent/*.md` in a project. A subagent can name another provider's
  model (`model: "providerID/modelID"`), which is how one model dispatches
  another. Built-in agents are listed by `rally debug agents` and `GET
  /api/agent`.
- **Commands** are Markdown files in `{command,commands}/`, one per command, with
  frontmatter for the description and the body as the template. Later
  definitions replace earlier ones entirely.
- **Skills** are a directory with a `SKILL.md`, or a top-level `*.md` file, under
  `skill/` or `skills/` in a config root. Discovery is bounded and breadth-first,
  skipping dot directories and `node_modules`, `.git`, `.venv`, `venv` and
  `__pycache__`; configured sources can also be directories or URLs. rally's own
  built-in skills are `rally` (this one), `report`, `team`, `design`,
  `design-principles`, `project-goals`, `empirical-research` and
  `browser`; `design` covers UI/UX design and screenshot critique;
  `design-principles` settles owner-taste tradeoffs, `project-goals`
  the measurable goals, `empirical-research` benchmark-first proof;
  `browser` is denied to every agent until a desktop browser attaches.
  In-memory skills read as `skill://<id>/SKILL.md` and their extra files as
  `skill://<id>/<path>`.

## [MCP servers](../../docs/USAGE.md)

```sh
rally mcp add <name> --global --url <remote-url>
rally mcp add <name> -- <command> [args...]
rally mcp list
rally mcp auth <name>
rally mcp logout <name>
```

Prefer the CLI because it preserves unrelated configuration, and use `--global`
unless the user explicitly wants project-local configuration. Remote servers use
OAuth by default; if `mcp list` reports a server needs authentication, tell the
user to run `/mcps` and sign in there rather than running `rally mcp auth`
through a shell tool, whose authorization link can be hidden in background
output. Use `{env:VAR}` headers instead of writing a secret into config.

## Plugins

```sh
rally plugin add <package>
rally plugin list [--builtin]
rally plugin check [target]
rally plugin update [target]
rally plugin remove <package>
```

Plugins run in a small Bun helper process downloaded on first use (set
`RALLY_BUN_PATH` to supply one). Built-in server plugins use upstream's ids
(`opencode.skill`, `opencode.browser`, `opencode.config.policy`, ...) on
purpose; `rally plugin list --builtin` and the TUI's `/plugins` show them. AI SDK
provider packages such as `@ai-sdk/deepseek` run in the same helper.

## Permissions and policies

Two separate mechanisms, and do not confuse them:

- **Permissions** are the runtime ask/allow/deny ruleset (`permissions` in
  config, per agent or globally) behind the ask-once-always-reject prompts for
  tools, shells and paths. `--auto` approves everything not explicitly denied.
- **Policies** (`policies` in config) are static statements controlling access
  to providers, integrations, MCP servers, skills, plugins, web search and
  tools. A denied provider leaves the catalog, a denied MCP server or skill
  disappears, and a denied tool call fails with "Blocked by configuration
  policy". `crates/rally-config/src/policy.rs` lists the actions.

## [Code Mode](../../docs/COMPATIBILITY.md)

The `execute` tool runs JavaScript in rally's own interpreter. Built-in tool
namespaces are called inside it as `tools.<namespace>.*` — for example
`tools.opencode.*` (sessions, worktrees, models, MCP resources) and
`tools.browser.*` — and `search({ namespace: "…" })` lists a namespace's tools
and their signatures. Use `search` before guessing a tool name or signature.
Results come back as compact JSON. The `opencode` namespace name is an
upstream-compatible identifier kept on purpose, like the names below.

## Subagents

The `subagent` tool dispatches a child session, always in the background; it
returns a handle at once and the parent gets a `<subagent>` report when the child
goes idle. A subagent may run a different provider's model. A stopped child
reports "Subagent cancelled".

## [The fleet rail and Connect](../../docs/ENVIRONMENTS.md)

rally connects every machine you own into one list through a **self-hosted
relay** — no VPN, no SSH, no open port. One machine runs the relay, then every
machine signs in to the same account key:

```sh
rally relay                                  # 127.0.0.1:7788 by default
rally connect setup --relay http://relay:7788 --name scraper
rally connect devices                        # who is online, and their agents
rally connect share buildbox                 # send this project through the relay
rally connect chat buildbox [--session ID]   # read another machine's chats
rally connect config grant|revoke|list       # fleet trust for carried provider keys
```

- The relay groups devices by account key, which defaults to the machine's `gh`
  user. Machines on different GitHub accounts never see each other; give them a
  shared `--account` key (repeatable, or `RALLY_CONNECT_ACCOUNT`) instead.
- A machine is online while its `rally serve` is polling the relay. The heartbeat
  reads `~/.config/rally/connect.json` once at boot, so restart `rally serve`
  after `rally connect setup`.
- Files travel sealed to the receiving device's key, landing under
  `~/.local/share/rally/share/<project>`.
- In the TUI, `ctrl+x e` opens the fleet rail's environment picker and `alt+1`…
  `alt+9` jump to active chats across machines. `docs/KEYMAP.md` has the keys and
  `docs/FLEET.md` the wire contract.

## The HTTP API

`rally serve` exposes the HTTP API (173 endpoints) and the web UI. The API is
described by an OpenAPI document served at `/openapi.json`; the source document
is `assets/openapi.json`, and `GET /api/info` reports readiness and version.

```sh
rally api get /api/info
rally api post /api/example --data '{"key":"value"}'
rally api get /api/example --header 'X-Example:value'
```

`rally api` accepts an HTTP method and path or an OpenAPI operation ID, uses the
same discovery and authentication as the TUI, and may start the background
service. In Code Mode, use the built-in tool namespace first and fall back to
`rally api` only for what it does not cover.

## Where data lives

| Path | Holds |
|---|---|
| `~/.config/rally/` | `rally.json` / `rally.jsonc`, `cli.json`, `connect.json`, `machines.json` |
| `~/.local/share/rally/` | `rally.db` (sessions, messages, credentials), `log/rally.log`, `share/`, `blobs/` |
| `~/.local/state/rally/` | `health.json` (the provider router's registry), `pty/` |
| `~/.cache/rally/` | downloaded ripgrep, Bun, the `opencode-pty` helper, npm packages |

Every path is XDG-derived and overridable (`XDG_CONFIG_HOME`, `XDG_DATA_HOME`,
`XDG_STATE_HOME`, `XDG_CACHE_HOME`), resolved in
`crates/rally-util/src/global.rs` (`APP = "rally"`); `rally debug paths` prints
them. rally **owns its data**: it never opens, migrates or writes another tool's
storage — not its database, not its config directory, not its data directory.
Reading another tool's config or history is always an explicit, read-only import.

## Upstream-compatible identifiers kept on purpose

A few surfaces keep upstream's names so existing configs, scripts and plugins
keep working. They are compatibility, not rally's own design — say so rather
than presenting them as rally's choices:

- The project config directory `.opencode/`.
- Environment variables: rally reads `RALLY_*` and accepts the upstream
  `OPENCODE_*` name as a fallback.
- Upstream-format config files (`opencode.json`, `opencode.jsonc`) as a
  read-only fallback.
- Plugin package names and ids, and `@opencode/ai/providers/*` catalog keys.
- The provider ids for the upstream-hosted model service (`opencode`,
  `opencode-go`), the version line and the HTTP headers.

## [Troubleshooting](../../docs/USAGE.md#troubleshooting)

Start by deciding whether the problem is the client, the shared background
server, or one project.

- Check the service with `rally service status` and the API with
  `rally api get /api/info`.
- Compare with `rally --standalone`, which runs the TUI with a private server, to
  isolate shared-service issues.
- Logs are in `~/.local/share/rally/log/rally.log`. Every panic is logged as
  `panicked` with its message and source line.
- Run one reproduction with `rally --log-level debug` when normal logs are not
  enough.
- Do not delete or edit the database, service registration or service config
  while diagnosing a problem. Back up persistent data first.
- Redact API keys, authorization headers, prompts, file contents and other
  sensitive data before sharing diagnostics. Use the `report` skill to file a
  bug.

## Contributing

Read `AGENTS.md` for the workflow rules, `docs/BUILDING.md` for building,
testing and releases, `docs/COMPATIBILITY.md` for compatibility
for where the port stands. Build with `cargo build -p rally` and do not set
`CARGO_TARGET_DIR`: one checkout, one cache.
