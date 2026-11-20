# RustingRally documentation index

This documentation set corresponds to the current code state of **RustingRally (Rally)** (version: `2026.02.23`).

## Quick links

- Project overview: `README.md`
- User guide: `USER_GUIDE.md`
- CLI: `docs/rally-cli.md`
- TUI: `docs/rally-tui.md`
- Server: `docs/rally-server.md`

## Module documentation

- `docs/rally-agent.md` – Agent registration, execution, and message handling
- `docs/rally-cli.md` – `rally` command and subcommands
- `docs/rally-command.md` – Slash command registration and rendering
- `docs/rally-config.md` – Configuration loading and merging
- `docs/rally-core.md` – Event bus and ID infrastructure
- `docs/rally-grep.md` – Code and text search abstraction
- `docs/rally-lsp.md` – LSP client and registry
- `docs/rally-mcp.md` – MCP client, OAuth, transport layer
- `docs/rally-permission.md` – Permission rules and decision engine
- `docs/rally-plugin.md` – Hook system and TS subprocess bridge
- `docs/rally-provider.md` – Multi-provider model adapter layer
- `docs/rally-server.md` – HTTP routes, event stream, control endpoints
- `docs/rally-session.md` – Session lifecycle and message flow
- `docs/rally-storage.md` – SQLite storage and repository layer
- `docs/rally-tool.md` – Built-in tools and tool registry
- `docs/rally-tui.md` – Terminal UI architecture and interaction
- `docs/rally-types.md` – Shared data types across modules
- `docs/rally-util.md` – Filesystem, logging, and common utilities
- `docs/rally-watcher.md` – Filesystem watcher

## Code and documentation conventions

- The command name is still `rally` (for compatibility with existing scripts).
- Documentation should follow the source code and `--help` output as the source of truth.
- Behaviour differences or refactoring plans are documented in `docs/overview/` (if that directory exists).
