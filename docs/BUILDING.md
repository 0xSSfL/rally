# Building and contributing

[← README](../README.md)

- [Requirements](#requirements)
- [Build the binary](#build-the-binary)
- [Version numbers](#version-numbers)
- [Include the web UI](#include-the-web-ui)
- [Rebuild the plugin helper](#rebuild-the-plugin-helper)
- [Testing](#testing)
- [Releases](#releases)
- [Repository layout](#repository-layout)

Before changing code, read [PORTING.md](PORTING.md) (the porting rules) and [STATE.md](STATE.md) (where the port
stands).

## Requirements

| Need | Notes |
|---|---|
| Linux x86_64 | The only tested platform |
| Rust via [rustup](https://rustup.rs) | Rust 1.88 or newer (edition 2024 with let chains); development and releases use 1.99 |
| A C compiler (`gcc` or `clang`) | For the bundled SQLite, zstd and `ring` |
| Disk space | About 15 GB for a full debug and test build; a release build needs less |

## Build the binary

```sh
git clone https://github.com/0xSSfL/rally.git
cd rally
cargo build --release -p rally
./target/release/rally --version
```

The release build is optimised and stripped. The binary is self-contained: it carries the plugin helper and,
optionally, the web UI.

It links only against the system C library, so it runs on machines with the same glibc version or newer. A
binary built on Ubuntu 24.04 needs glibc 2.39, which means Ubuntu 24.04, Debian 13, Fedora 40 or newer. For older
systems, use the release's glibc 2.17 builds, or build the same way the release does:
`cargo zigbuild --release -p rally --target x86_64-unknown-linux-gnu.2.17` with
[cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild).

### Which build to run

`[profile.release]` uses `lto = "fat"` with `codegen-units = 1` (see the root `Cargo.toml`): a smaller binary,
but the final link re-optimises the whole program single-threaded, so it costs minutes even when one file
changed. Use the profile that matches what you are doing — all three write into the same `./target`, so they
share one cache:

| Command | Binary | Roughly | Use it for |
|---|---|---|---|
| `cargo build -p rally` | `./target/debug/rally` | seconds to rebuild | editing code and trying it |
| `cargo build --profile release-fast -p rally` | `./target/release-fast/rally` | a minute or two | timing or behaviour that only shows up optimised |
| `cargo build --release -p rally` | `./target/release/rally` | many minutes | a binary you ship or hand to someone |

The first build of any profile compiles every dependency and takes a while; after that, a rebuild recompiles
only what changed.

`release-fast` inherits the release profile but uses `lto = "thin"` and `codegen-units = 16`, so a change costs a
fraction of the full release link, at the price of a slightly larger, slightly slower binary. It is **not** what
releases are cut from.

Do not set `CARGO_TARGET_DIR` for everyday work. It is a second cache: the artifacts you already built are
invisible to it, so everything recompiles, and both `./target` and the other directory end up holding a binary —
with no way to tell from `--version` which one you just ran. A worktree (`wt/<branch>`) gets its own `./target`
by construction, which is expected; everything inside one checkout shares that checkout's cache.

## Version numbers

The build works out its version from the git tags, the same way the release workflow does:

| Checkout | `rally --version` |
|---|---|
| Exactly at tag `v0.2.2` | `rally v0.2.2+<commit> (opencode 2.2.5)`, the same as that release's binary |
| Three commits after `v0.2.2` | `rally v0.2.2+3.<commit> (opencode 2.2.5)` |
| No `v*` tag | `rally v20261027.124153+<commit> (opencode 2.2.5)`: the build time in UTC |
| Not a git checkout | The build time and a random hash |

- **Fetch tags first:** run `git fetch --tags` so the latest tag is there.
- **Set it yourself:** build with `RALLY_BUILD_VERSION`, for example
  `RALLY_BUILD_VERSION=1.0.0+$(git rev-parse --short HEAD) cargo build --release -p rally`.
- **Tag format:** release tags must be `vMAJOR.MINOR.PATCH`, such as `v0.2.2`. `rally upgrade` and the update check
  ignore anything else.

## Include the web UI

The web UI is upstream's web app, about 24 MB, so it isn't committed. Without it, `rally serve` answers 404 for web
pages, the same as an upstream build made with `--skip-web-ui`. The TUI and CLI don't need it.

To include it, build it from an upstream checkout at `v2.2.5` with Bun 1.4.4, then rebuild rally. The archive is
embedded at compile time. If `node` is on your `PATH`, it must be Node 22.12 or newer (or 20.19+), because the
app's bundler runs under it.

```sh
git clone https://github.com/anomalyco/opencode.git ../opencode
(cd ../opencode && git checkout v2.2.5 && bun install)
BUN=bun scripts/build-web-ui.sh ../opencode     # writes crates/rally/web-ui/app-archive.bin
cargo build --release -p rally
```

At runtime rally looks for the web UI in this order:

1. the `RALLY_WEB_UI` environment variable (an archive file or an unpacked `dist` folder);
2. the archive embedded in the binary;
3. an `app-archive.bin` file next to the binary.

## Rebuild the plugin helper

`crates/rally-plugin/host/dist/host.js` is committed, so building rally never needs Bun. If you change the helper's
TypeScript (`crates/rally-plugin/host/src/`), rebuild the bundle with Bun 1.4.4. You need an upstream checkout at
`v2.2.5` with `bun install` run:

```sh
BUN=/path/to/bun-1.4.4 scripts/build-plugin-host.sh ../opencode
```

## Testing

```sh
cargo test --workspace --no-fail-fast
```

Some tests need the upstream checkout, the upstream binary or Bun 1.4.4. They find these in a working folder named
by `RALLY_SCRATCH`, and are skipped when it isn't set:

```
$RALLY_SCRATCH/src/opencode                         upstream checkout (tag v2.2.5, `bun install` done)
$RALLY_SCRATCH/up-dist/cli-linux-x64/bin/opencode   upstream binary built from that checkout
$RALLY_SCRATCH/bun144/bun-linux-x64/bun             Bun 1.4.4
```

```sh
export RALLY_SCRATCH=$HOME/rally-scratch
export RALLY_BUN_PATH=$RALLY_SCRATCH/bun144/bun-linux-x64/bun
cargo test --workspace --no-fail-fast
python3 -B scripts/parity.py -q              # side-by-side comparison with upstream (~25 min)
```

- **Keep real data safe:** run tests and parity runs with isolated `XDG_*_HOME` folders and `OPENCODE_TEST_HOME`,
  so they never touch your opencode data. [PORTING.md](PORTING.md) has the details.
- **Upgrade tests:** `crates/rally/tests/upgrade.rs` points copies of the binary at a local stand-in for GitHub with
  `RALLY_TEST_RELEASES_API`. It sets the build they report with `RALLY_TEST_BUILD_VERSION`, which is only honoured
  together with the first; both are for tests only.
- **Replaying a real release:** with `$RALLY_SCRATCH/releases/v0.1.1/` holding that release's `release.json` (the
  API's answer), `SHA256SUMS` and Linux x86_64 archive, the upgrade tests also replay it.

## Running rally

- **Tests:** `cargo test -p rally-tui --lib` — the terminal UI library suite (the full suite is
  `cargo test --workspace --no-fail-fast`, see [Testing](#testing)).
- **Build and run:** `cargo build --release -p rally`, then `./target/release/rally`
  (`rally service start` runs it in the background instead of the foreground).

## Releases

Push a three-part `v*` tag to publish a release:

```sh
git tag v1.0.0
git push origin v1.0.0
```

| Workflow | What it does |
|---|---|
| [`release.yml`](../.github/workflows/release.yml) | Builds the web UI once, then rally for linux-x64, linux-arm64, darwin-arm64 and windows-x64 (about 15 minutes), and publishes them with `SHA256SUMS` on the tag's release. The binaries report `<tag>+<commit>` |
| [`release-glibc2.17.yml`](../.github/workflows/release-glibc2.17.yml) | Runs after `release.yml` succeeds. It builds the two Linux targets with cargo-zigbuild against glibc 2.17, checks that no newer glibc symbol is used, and adds `rally-<tag>-linux-<arch>-glibc2.17.tar.gz` to the release and `SHA256SUMS`. These builds report the `-glibc2.17` platform, so `rally upgrade` keeps them on that variant |

- **Rebuild an existing tag:** run either workflow from the Actions tab with the tag name. Re-running
  `release.yml` triggers `release-glibc2.17.yml` again afterwards.
- **If the web UI fails:** the binaries are built without it. The step's last output lines appear as an
  annotation on the run page.

## Repository layout

| Path | What it holds |
|---|---|
| `crates/rally` | The `rally` binary: CLI commands, serve and service modes, upgrade, web UI embedding |
| `crates/rally-core` | Sessions, the agent loop, permissions, agents, skills, MCP, plugins, worktrees, v1 import |
| `crates/rally-backend` | The HTTP API, on top of rally-core |
| `crates/rally-server` | HTTP/SSE server, auth, CORS, web UI serving, generated API types |
| `crates/rally-tui` | The terminal UI (ratatui), full and mini modes |
| `crates/rally-ai` | Model catalogue (models.dev), provider protocols, credentials and OAuth, AI SDK route |
| `crates/rally-tools` | Built-in tools, ripgrep, websearch, output truncation |
| `crates/rally-codemode` | JavaScript interpreter for the Code Mode `execute` tool |
| `crates/rally-plugin` | The Bun plugin helper (`host/`) and the Rust side of its protocol |
| `crates/rally-mcp` | MCP client: stdio, streamable HTTP, OAuth |
| `crates/rally-config` | Config schema, discovery, normalisation, policies |
| `crates/rally-storage` | SQLite database, migrations, event projectors |
| `crates/rally-schema` | IDs, messages, session events |
| `crates/rally-git` | Git, snapshots, worktree strategy, VCS |
| `crates/rally-tunnel` | OpenTunnel client for `pair --remote` |
| `crates/rally-persistent-pty` | Client for the `opencode-pty` daemon |
| `crates/rally-util` | Paths, logging, JSONC, file locks, tracing headers |
| `assets/` | Verbatim upstream assets: prompts, themes, models.dev snapshot, OpenAPI document, SQL migrations |
| `docs/` | These guides, the specifications (`spec/`), parity results, porting rules and status |
| `scripts/` | Install script, parity suite, mock provider, web UI and plugin helper builds, sandbox launcher |

Most crates have a `README.md` with their API and any known differences from upstream.
