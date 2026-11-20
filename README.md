## Left panel & prefix keys

Rally opens with a persistent left panel:

- **Environment** — the machine you're currently in (local or an SSH host), shown once at the top. The full list isn't displayed.
- **Sessions** — your Rally chats, with the active one marked.

Switch environments with `/env` (also `/environment` or `/machine`), or the prefix key `ctrl+b` then `e`. This opens a picker; use Up/Down and Enter.

Prefix keys (leader): `ctrl+b` (or `ctrl+x`) then:
- `n` new session · `l` switch session · `e` switch environment · `m` model · `a` agent
- `b` toggle panel · `s` status · `?` help · `q` quit

# RallyRust

**A Rust implementation of Rally**

RallyRust is the Rust implementation and evolution of Rally. It provides a full CLI/TUI/Server workflow for local AI coding agents, session management, tool invocation, MCP/LSP integration, and plugin extensions.

## Current status

- Project name: `RallyRust`
- Executable: `rally` (kept for backward compatibility)

## Feature overview

- **Interaction modes:** TUI (default), CLI single run, HTTP server, Web/ACP mode
- **Sessions:** Create, continue, fork sessions; import/export
- **Tool system:** Built-in read/write/edit, shell, patch, and related tools
- **Model support:** Multiple providers, agent mode switching
- **Extensibility:** Plugin bridge (including TS plugins), MCP, LSP
- **Terminal:** Improved layout, collapsible sidebar, syntax highlighting, path completion

## Quick start

### 1. Requirements

- Rust stable
- Cargo
- Git (recommended)

### 2. Build

```bash
cargo build -p rally-cli
```

### 3. Use this project's binary

To avoid running another Rally (e.g. npm/global) on your PATH when using RallyRust, run from the **repo root**:

- **`./target/debug/rally`** after `cargo build -p rally-cli`
- **`cargo run -p rally-cli --`** to always use this repo's version

### 4. Show help

```bash
./target/debug/rally --help
```

or

```bash
cargo run -p rally-cli -- --help
```

### 5. How to run

- Default: start TUI:

```bash
cargo run -p rally-cli --
```

- Start TUI explicitly:

```bash
cargo run -p rally-cli -- tui
```

- Single non-interactive run:

```bash
cargo run -p rally-cli -- run "Check this repo for risks"
```

- Start HTTP server:

```bash
cargo run -p rally-cli -- serve --port 3000 --hostname 127.0.0.1
```

## CLI commands overview

From the repo root use `./target/debug/rally` or `cargo run -p rally-cli --`. These commands match the current `./target/debug/rally --help`:

- `tui` – Start interactive terminal UI
- `attach` – Attach to a running server
- `run` – Run a single message
- `serve` – Start HTTP server
- `web` – Start headless server and open web UI
- `acp` – Start ACP server
- `models` – List available models
- `session` – Session management
- `stats` – Token/cost statistics
- `db` – Database tools
- `config` – Show configuration
- `auth` – Credential management
- `agent` – Agent management
- `debug` – Debugging and troubleshooting
- `mcp` – MCP management
- `export` / `import` – Export/import sessions
- `github` / `pr` – GitHub-related features
- `upgrade` / `uninstall` – Upgrade and uninstall
- `generate` – Generate OpenAPI spec
- `version` – Show version

Subcommand help:

```bash
./target/debug/rally tui --help
./target/debug/rally run --help
./target/debug/rally serve --help
./target/debug/rally session --help
```

## Configuration

Configuration is merged from the following paths in priority order (searched upward):

- `rally.jsonc`
- `rally.json`
- `.rally/rally.jsonc`
- `.rally/rally.json`

Global config default path:

- Linux/macOS: `~/.config/rally/rally.jsonc` (or `.json`)

See: `docs/rally-config.md`

## Repository structure

- `crates/rally-cli` – CLI entrypoint (binary: `rally`)
- `crates/rally-server` – HTTP/SSE/WebSocket server
- `crates/rally-tui` – Terminal UI
- `crates/rally-session` – Sessions and messages
- `crates/rally-tool` – Tool registration and execution
- `crates/rally-provider` – Model provider adapters
- `crates/rally-plugin` – Plugin system and subprocess bridge
- `crates/rally-mcp` – MCP client and registration
- `crates/rally-lsp` – LSP support
- `crates/rally-storage` – SQLite storage

## Development and validation

```bash
cargo fmt
cargo check
cargo clippy --workspace --all-targets
```

Minimal check (typical):

```bash
cargo check -p rally-cli
cargo check -p rally-tui
```

## Documentation

- User guide: `USER_GUIDE.md`
- Docs index: `docs/README.md`
- CLI: `docs/rally-cli.md`
- TUI: `docs/rally-tui.md`
- Server: `docs/rally-server.md`
- Tools: `docs/rally-tool.md`
- Provider: `docs/rally-provider.md`
- Config: `docs/rally-config.md`

## Notes

- The executable name remains `rally` for backward compatibility. RallyRust is the project name.
