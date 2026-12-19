# rally

**rally is a fast terminal AI coding agent written in Rust**, with its own CLI, TUI, HTTP API and agent
loop, and it starts faster and uses far less memory than the reference implementation it is measured
against.

- **Its own identity:** the binary is `rally`, the logo is rally's block logo, and config/data live under the XDG
  `rally` folders (`~/.config/rally/`, `~/.local/share/rally/`, ...). Providers and models live in
  `~/.config/rally/rally.json`; an upstream-format config is accepted as a read-only fallback. A few
  upstream-compatible surfaces (project config directory, environment variables, HTTP headers, plugin package
  names) are kept on purpose so existing configs and scripts keep working.
- **Up to date:** it tracks upstream **2.3.1** (tag `v2.3.1`, commit `c769de8`) and is compared against it side by
  side ([how](docs/COMPATIBILITY.md#how-it-is-compared)).
- **One self-contained binary:** TUI, server and web UI. It upgrades itself from its own releases with `rally upgrade`.

> [!NOTE]
> Because rally uses its own data folder, it does not migrate or modify another agent's sessions or
> credentials. To keep test data isolated, use the [sandbox](docs/USAGE.md#try-it-safely).

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/0xSSfL/rally/main/scripts/install.sh | bash
```

No curl? Use `wget -qO- https://raw.githubusercontent.com/0xSSfL/rally/main/scripts/install.sh | bash`.

The script installs the latest release for your system as `~/.local/bin/rally` (no root needed), checks it against
the release checksums and adds `~/.local/bin` to your `PATH` if it isn't there. Run it again to update; if rally was
already installed, it also restarts the background service.

| Platform | Supported |
|---|---|
| Linux x86_64 and ARM64 | glibc 2.17 or newer: RHEL/CentOS 7+, Ubuntu 14.04+, Debian 8+ (not Alpine/musl) |
| macOS | Apple silicon |
| Windows x86_64 | Download the `.zip` from [Releases](https://github.com/0xSSfL/rally/releases) |

Installer options, manual installs and upgrading: **[docs/INSTALL.md](docs/INSTALL.md)**.

## Quick start

```sh
rally auth login                            # sign in to a provider (or use /connect in the TUI)
rally                                       # open the TUI
rally run "explain this repo" -m provider/model
rally serve                                 # HTTP API and web UI in the foreground
rally upgrade                               # install the latest release
rally --help
```

The TUI starts a background server that keeps running after you quit, like upstream's, so later runs connect
instantly. Manage it with `rally service status|stop|restart`, or run `rally --standalone` to skip it. More in
**[docs/USAGE.md](docs/USAGE.md)**.

Native hosted Zen free models use Bun networking without any configuration, because the official
gateways only serve anonymous free-tier requests to a client whose transport they accept; a request
that carries a real credential stays on Rust.
`rally --standalone run -m opencode/subq-savant-1.4-free "Hello"` works as shipped.
`RALLY_ZEN_BUN_TRANSPORT=1` forces Bun for every eligible Zen host, and `=0` forces Rust everywhere.
Rust remains the default for all other providers. This is unofficial compatibility support, not a
promise of free/unlimited access; quotas and provider restrictions still apply.
See [transport setup, security limitations and tests](crates/rally-ai/README.md#hosted-zen-http-transport).

### Your other machines (Connect)

Rally connects your other machines through a self-hosted relay, without a VPN or open port.
One of them runs the relay, then every machine signs in to the same account key:

```sh
rally relay                                  # on any machine you can reach; listens on 127.0.0.1:7788
rally connect setup --relay http://relay:7788 --name scraper   # on each machine
rally connect devices                        # who is online, and which agents they have
rally                                        # open the TUI; the fleet rail (ctrl+x e) lists the machines
```

**Machines on different GitHub accounts.** By default the account key is each machine's `gh` user, so a server
signed in as `SouhaibKarbous` and a laptop signed in as `0xSSfL` land in different groups and never see each other.
Give them a shared key instead — the same key on every machine: any string works, and one machine can join several
groups:

```sh
# on the server
rally connect setup --relay http://relay:7788 --name scraping --account souhaib

# on the laptop, joining both your accounts
rally connect setup --relay http://relay:7788 --name laptop \
  --account souhaib --account gh:81821313

# or via the environment (comma separated)
RALLY_CONNECT_ACCOUNT=souhaib,gh:81821313 rally connect setup --relay http://relay:7788 --name laptop
```

Every machine given the same key appears in one list. A machine registered in two groups is still one row: its
`last_seen` comes from whichever copy the relay saw most recently.

Tasks travel as X25519 + AES-256-GCM sealed frames, so the relay only ever sees ciphertext. A machine counts as
online while `rally serve` is polling it; tell rally how to reach a device (`url`, or an `ssh` host) in
`~/.config/rally/machines.json`. The relay never carries addresses, by design.

Files can travel the same way — no SSH needed:

```sh
rally connect share scraping    # send this project to the scraping server through the relay
```

### Voice dictation

`alt+v` in the prompt records from the microphone, transcribes it locally and puts the text at the
cursor; press it again to stop, or `esc` to cancel. The transcript is sent automatically once speech
ends (`autoSend` defaults to `true`); set `autoSend` to `false` to only insert it (if a dialog is
open, the text is inserted and kept instead of sent).

Every key is optional, in the `voice` block of `cli.json` (`~/.config/rally/cli.json`):

```json
{
  "voice": {
    "python": "~/Work/voice-agent/.venv/bin/python",
    "sourceDir": "~/Work/voice-agent/src",
    "model": "base.en",
    "modelDir": "~/Work/voice-agent/models/whisper",
    "autoSend": true,
    "thresholdDb": -40,
    "silenceMs": 900,
    "noSpeechMs": 6000,
    "maxMs": 30000,
    "device": null,
    "keepWav": false,
    "wavDir": null
  }
}
```

`RALLY_VOICE_PYTHON`, `RALLY_VOICE_SOURCE`, `RALLY_VOICE_MODEL_DIR` and `RALLY_VOICE_MODEL` override the
interpreter, the `voice_agent` source folder, the model folder and the model name. Recording needs
`arecord` (ALSA), with `parec` as the fallback.

### Fleets & machines

rally manages one machine per session — your laptop, or any machine you connected
through the relay. The full model — what a machine is, how the relay groups
them (the account key that decides whether two machines see each other), the
`rally serve` heartbeat, the fleet rail in the TUI — is documented in
**[docs/ENVIRONMENTS.md](docs/ENVIRONMENTS.md)**.

## Speed and size

Linux x86_64, the official upstream 2.2.7 release binary and an rally release build (mimalloc and whole-program
optimisation, after v0.3.4), the same mock model and isolated folders; medians of 9 runs (5 server starts), measured
2026-11-17:

| Measure | upstream 2.2.7 | rally |
|---|---:|---:|
| `run` with one tool call | 1.92 s | **0.73 s** |
| Server ready after start | 284 ms | **50 ms** |
| Idle server memory | 147 MB | **29 MB** |
| Peak memory during `run` | 313 MB | **228 MB** |
| Binary size (web UI included) | 259 MB | **103 MB** |

## Compatibility at a glance

| Status | Areas |
|---|---|
| ✅ **Same as upstream** | Sessions and history, the agent loop, permissions, built-in tools, Code Mode, agents/commands/skills, config and policies, all chat providers and sign-in methods (API keys, OAuth, ChatGPT, GitHub Copilot, Azure, AWS and Google cloud credentials, the Claude Agent provider), MCP servers, server plugins and AI SDK packages, the editor integration (ACP), the full TUI and `rally mini`, web UI, HTTP API (173 endpoints), `/goal`, session warming, background compaction, background service, git and worktrees, Mercurial, the desktop browser attachment, `--wizard`, v1 history import |
| 🟡 **Small differences** | Plugins run in a Bun helper that is downloaded on first use; a few error texts; code-block colours in `rally mini` |
| ⛔ **Not yet** | TUI plugins, speech and video models, image previews in the terminal, a few other experimental features |
| ✨ **Different on purpose** | A working status line in the TUI, `rally upgrade` from rally's own releases, `rally --version` shows rally's own version |

274 of 280 side-by-side scenarios produce identical output against upstream 2.3.1; the other six differ only by
the renames, the test build's file name, two upstream timing races and the order of instantly failing tool calls. Details: **[docs/COMPATIBILITY.md](docs/COMPATIBILITY.md)**.

CI runs the whole test suite on macOS, Windows and Linux ARM on every push to main; the side-by-side comparison with
upstream runs on Linux x86_64.

## Build from source

```sh
git clone https://github.com/0xSSfL/rally.git && cd rally
cargo build -p rally                    # needs Rust 1.88+ and a C compiler
./target/debug/rally --version          # every feature; rebuilds are quick after the first
```

For a binary to ship, `cargo build --release -p rally` (minutes: the release profile uses fat LTO).
`cargo build --profile release-fast -p rally` is the middle ground. All three share `./target` — don't set
`CARGO_TARGET_DIR`, or you will get a second cache and two binaries at two paths.

Web UI, version stamping, tests and releases: **[docs/BUILDING.md](docs/BUILDING.md)**.

## Documentation

| Guide | What's in it |
|---|---|
| [Install and upgrade](docs/INSTALL.md) | Installer options, release files, manual install, `rally upgrade`, `rally uninstall` and update checks |
| [Using rally](docs/USAGE.md) | Commands, the background service, sandbox, environment variables, certificates, troubleshooting |
| [Machines and the fleet](docs/ENVIRONMENTS.md) | Machines, the relay, the account groups, the fleet rail in the TUI |
| [Keymap](docs/KEYMAP.md) | The `ctrl+x` leader keymap, the message-nav keys, the copy-mode chord |
| [Compatibility](docs/COMPATIBILITY.md) | What matches upstream, what differs and what's missing, and how it's compared |
| [Building and contributing](docs/BUILDING.md) | Building, web UI, testing, releases, repository layout |
| [Parity results](docs/PARITY.md) | The side-by-side comparison with upstream, scenario by scenario |
| [Porting rules](docs/PORTING.md) and [state](docs/STATE.md) | How the port is done, and where it stands |
