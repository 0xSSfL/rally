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

Before changing code, read [AGENTS.md](../AGENTS.md) for the workflow rules.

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

The desktop GUI has its own look-alike profile names. It is a standalone crate
(`crates/rally-desktop/src-tauri/`, own `Cargo.lock`, excluded from the root workspace), so the root
profiles above do not apply to it: its `release` is thin LTO + `codegen-units = 1` + strip, and
`npm run desktop:build` builds its `fast-release` profile (no LTO, `codegen-units = 16`, incremental)
for local iteration. `release-fast` (root, CLI) and `fast-release` (desktop) are different profiles in
different crates — neither name is a typo.

### Where the download size goes

Measured on the merged-main artifacts (2026-12-28): the desktop AppImage is about 153 MB and the CLI
tarball about 62 MB. The frontend is not the problem: `vite build` output (`crates/rally-desktop/dist`)
is about 2.1 MB total (about 1.6 MB minified JS, 0.43 MB fonts, 0.08 MB CSS), embedded in the desktop
binary. Almost all of the AppImage is the bundled native stack — WebKitGTK/GTK and, because
`bundleMediaFramework` is on in `tauri.conf.json`, GStreamer and its plugins — which is also why the
`.deb`/`.rpm` are far smaller: they declare the system stack instead of carrying it. The Tauri bundler
adds the WebKitGTK/GTK dependencies itself (`libwebkit2gtk-4.1-0` + `libgtk-3-0` in the `.deb`,
`libwebkit2gtk-4.1.so.0()(64bit)` + `libgtk-3.so.0()(64bit)` in the `.rpm`), and `tauri.conf.json`
adds the GStreamer plugin packages explicitly (`gstreamer1.0-plugins-{base,good,bad}` +
`gstreamer1.0-libav`, and the `gstreamer1-*` equivalents for rpm) — the media framework is the part
the bundler does not declare for you. Both formats ship beside the AppImage in releases
(`release.yml`) and are built and uploaded by `desktop.yml` too, so a bundling regression surfaces in
CI, not at release time. To see the split yourself: `./Rally*.AppImage --appimage-extract` and
`du -sh squashfs-root/usr/lib/* | sort -h`. Turning `bundleMediaFramework` off would shrink the
AppImage a lot but breaks video playback on systems without the plugins (that is what
`scripts/verify-appimage-media.sh` guards), so it stays on.

AppImage anatomy, audited 2026-12-28 on the `desktop.yml` artifact at `261117d`
(`Rally Desktop_0.3.0_amd64.AppImage`, 152.6 MB on disk, `fast-release` profile — so the app binary
below is the no-LTO build, an upper bound for the release one). Extracted apparent size is 449 MB:
`usr/lib` 430 MB (96%), `usr/bin/rally-desktop` 15.0 MB (3%), `usr/share` 3.5 MB. Top contributors
(apparent, uncompressed): `libwebkit2gtk-4.1` 90 MB, `libjavascriptcoregtk-4.1` 34 MB,
`libicudata` 30 MB (ICU total 36 MB), the media stack pulled in by `bundleMediaFramework`
(GStreamer plugins 24 MB plus libavcodec/x265/codec2/aom/vpx/flite and friends, about 114 MB in
total), and the GTK/glib/cairo/pango/rsvg stack about 56 MB. There is no `usr/share/locale` at all,
`usr/share/doc` is 3.3 MB of copyright files, and the bundled libraries and the app binary are
stripped (no `.symtab`/debug sections). Seven duplicate-file groups over 100 kB waste 28.6 MB of
*apparent* size — linuxdeploy copies some libraries under each soname instead of symlinking
(`librsvg-2.so{,.2,.2.48.0}` is 11 MB three times, `libgio-2.0` 2 MB three times, plus pango,
gobject and gdk-pixbuf) — but squashfs deduplicates identical files, so the download cost of those
copies is small; fixing them is upstream linuxdeploy behaviour, not a 28 MB saving. Conclusion:
there is no fat to trim inside the AppImage beyond what the `.deb`/`.rpm` already avoid, and all
Rust+frontend size work together moves the AppImage by at most the 15 MB binary.

`build.removeUnusedCommands` is on in `tauri.conf.json`: Tauri drops core/plugin commands that no
capability file allows (here: everything outside `core:default`, `core:webview:allow-set-webview-zoom`
and `dialog:allow-open`). Rally's own commands are unaffected — they have no ACL manifest, so the
handler keeps them all — and no capability is added dynamically at runtime, which is the case this
option cannot see. Narrowing `core:default` to the individual core commands actually used would
prune more; that is a capability audit, not a build flag.

### Thin vs fat LTO (desktop): not yet measured

The desktop `release` profile is thin LTO; whether fat would shrink or speed it enough to pay its
longer link is unmeasured. It was not measured on 2026-12-28 because the audit machine had no
WebKitGTK development libraries and no warm `src-tauri/target`, so both sides would have been cold
full builds (whisper.cpp included) competing with other work for RAM — a bad measurement, not just a
slow one. The `release-fat` profile in `src-tauri/Cargo.toml` exists so the A/B is one variable.
On a machine with the desktop system dependencies and a warm cache:

```sh
cd crates/rally-desktop && npm ci && npm run build   # dist/ for generate_context!
cd src-tauri
time cargo build --release --locked                  # thin (what releases ship)
time cargo build --profile release-fat --locked      # fat, otherwise identical
ls -l target/release/rally-desktop target/release-fat/rally-desktop
```

Compare binary size, the two `time` results, and cold-start time of each binary on the same machine;
only switch the release profile if fat wins by more than noise, since CI pays the link on every
release. The CLI side needs no A/B: its `release` is already fat and `release-fast` thin (above).

In the CLI tarball, the big embedded pieces are the web UI archive (about 24 MB, see below), the
models.dev snapshot (`assets/models-dev/snapshot.txt`, embedded with `include_str!`), and the plugin
host bundle (`crates/rally-plugin/host/dist/host.js`, about 2.6 MB) — the rest is the stripped,
fat-LTO binary itself. `panic = "abort"` would shave a little more but changes unwind behaviour
(`catch_unwind` in plugins/tools), so it is not set.

### Profile-guided optimisation (PGO) and sccache: not used, on purpose

PGO is feasible but not the default and not in CI. It needs two full release builds (the fat-LTO link
is the expensive part, paid twice), a representative training workload, and `llvm-profdata` matched to
the pinned toolchain; the expected gain for an I/O-bound agent TUI is small (single-digit percent CPU,
unmeasured here) and it does nothing for download size. If you want to try it locally:

```sh
rustup component add llvm-tools-preview
RUSTFLAGS="-Cprofile-generate=/tmp/rally-pgo" cargo build --release -p rally
./target/release/rally   # exercise a representative session, then quit
"$(rustc --print sysroot)/lib/rustlib/x86_64-unknown-linux-gnu/bin/llvm-profdata" \
  merge -o /tmp/rally-pgo/merged.profdata /tmp/rally-pgo
RUSTFLAGS="-Cprofile-use=/tmp/rally-pgo/merged.profdata" cargo build --release -p rally
```

Measure against the plain release binary on the same workload before believing any gain; do not ship a
PGO binary built from an unrepresentative profile. (BOLT is the same story, plus a relocations-enabled
link.)

sccache is likewise not adopted: CI already restores dependency artifacts with `Swatinem/rust-cache`,
and sccache cannot cache the final LTO link that dominates release builds, so it would add a service
and a failure mode for the part that is already cached. It could help local builds across many
worktrees (each worktree has its own `target/`), where `RUSTC_WRAPPER=sccache` is a per-developer
choice, not a repo setting.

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
  so they never touch your upstream data.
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
| [`release.yml`](../.github/workflows/release.yml) | Builds the web UI once, then rally for Linux x64/arm64 (including glibc 2.17 variants) and the desktop AppImage/.deb/.rpm, and publishes them with `SHA256SUMS` on the tag's release. The binaries report `<tag>+<commit>` |

- **Rebuild an existing tag:** run the release workflow from the Actions tab with the tag name.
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
| `docs/` | User and developer guides |
| `scripts/` | Install script, parity suite, mock provider, web UI and plugin helper builds, sandbox launcher |

Most crates have a `README.md` with their API and any known differences from upstream.
