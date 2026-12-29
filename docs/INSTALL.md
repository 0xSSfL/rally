# Install and upgrade

[← README](../README.md)

- [Install script](#install-script)
- [Release files](#release-files)
- [Manual install](#manual-install)
- [Upgrading](#upgrading)
- [Update checks in the TUI](#update-checks-in-the-tui)
- [Versions](#versions)

## Install script

> **Pre-release:** no packaged release is published yet. The installer and
> `rally upgrade` start working with the first release (v0.3.0, Linux).
> Until then, build from source (see the README).

```sh
curl -fsSL https://raw.githubusercontent.com/0xSSfL/rally/main/scripts/install.sh | bash
# or
wget -qO- https://raw.githubusercontent.com/0xSSfL/rally/main/scripts/install.sh | bash
```

[`scripts/install.sh`](../scripts/install.sh) runs as your user, with no root needed. It:

1. **Picks the release file** for your OS and CPU. On Linux with glibc older than 2.35 (RHEL/CentOS 7 and 8,
   Ubuntu 20.04, Debian 11 and so on) it takes the glibc 2.17 build.
2. **Checks the download** against the release's `SHA256SUMS` and runs the new binary once.
3. **Installs it** as `~/.local/bin/rally`, replacing an older copy.
4. **Adds `~/.local/bin` to your `PATH`** if it isn't there yet, in your shell's startup file (`~/.bashrc`,
   `~/.zshrc`, fish's `config.fish`, or `~/.profile`). Open a new shell afterwards.
5. **Restarts the background service** (`rally service restart`) on the new binary if rally was already installed.

Options go after `bash -s --`, or set the environment variable instead:

```sh
curl -fsSL https://raw.githubusercontent.com/0xSSfL/rally/main/scripts/install.sh | bash -s -- --version v0.3.0
```

| Option | Variable | Effect |
|---|---|---|
| `--version <tag>` | `RALLY_VERSION` | Install that release instead of the latest |
| `--dir <dir>` | `RALLY_INSTALL_DIR` | Install into `<dir>` instead of `~/.local/bin` |
| `--no-modify-path` | `RALLY_NO_MODIFY_PATH=1` | Leave shell startup files alone |
| `--no-restart` | `RALLY_NO_RESTART=1` | Don't restart the background service |

If another `rally` comes earlier on your `PATH` (for example an old `/usr/bin/rally`), the script warns you. Remove
the old copy so `rally` runs the new one.

## Release files

Every [release](https://github.com/0xSSfL/rally/releases) has these files, plus `SHA256SUMS`:

| File | Runs on |
|---|---|
| `rally-<tag>-linux-x64.tar.gz` | Linux x86_64, glibc 2.35 or newer (Ubuntu 22.04, Debian 12 and later) |
| `rally-<tag>-linux-arm64.tar.gz` | Linux ARM64, glibc 2.35 or newer |
| `rally-<tag>-linux-x64-glibc2.17.tar.gz` | Linux x86_64, glibc 2.17 or newer (RHEL/CentOS 7, Ubuntu 14.04, Debian 8 and later) |
| `rally-<tag>-linux-arm64-glibc2.17.tar.gz` | Linux ARM64, glibc 2.17 or newer |
| `rally-desktop-<tag>-linux-x64.AppImage` / `.deb` / `.rpm` | Desktop GUI (Linux x86_64) |

The glibc 2.17 files are the same code linked against an older glibc. Musl-based systems such as Alpine aren't supported. Every binary includes the web UI.

## Manual install

1. Download the file for your platform and `SHA256SUMS` from the release.
2. Check it: `sha256sum -c SHA256SUMS --ignore-missing`.
3. Unpack it and put `rally-<tag>-<platform>/rally` somewhere on your `PATH`.

## Upgrading

```sh
rally upgrade            # the latest release (alias: rally update)
rally upgrade 0.2.0      # a given release, also an older one
```

`rally upgrade` works however rally was installed:

- **It verifies before replacing.** It downloads the release file for this build's platform, checks it against
  `SHA256SUMS` and runs the new binary once. Then it replaces its own executable. On Linux/macOS it also keeps
  the outgoing binary next to it as `rally.old` until the next upgrade — rename it back if the new build
  misbehaves. That copy is best-effort (a hardlink; a filesystem that refuses it does not block the upgrade),
  so check it exists before relying on it. On Windows the outgoing `rally.exe.old` is removed on the next
  start, so it is not a durable rollback there.
- **It needs write access to its folder.** The new file is written next to the old one, so for `/usr/local/bin`,
  run it with `sudo`.
- **It handles the background service.** A running service is restarted on the new version; a stopped one stays
  stopped.
- **It keeps the build variant.** A glibc 2.17 build upgrades to the glibc 2.17 build of the new release.
- **A local build asks first.** A build not made from a release tag asks before replacing itself; pass `--yes`
  when there's no terminal to ask in.
- **`--method` is ignored.** It's accepted for upstream compatibility, but rally always installs from its own
  releases.
- **Rate limits:** set `GITHUB_TOKEN` (or `GH_TOKEN`) if GitHub's limit of 60 API requests an hour gets in the way.

### Desktop app updates

The desktop GUI checks the same GitHub releases on launch and shows a banner when a newer version exists;
**Settings → Updates** shows the current and latest versions, release notes, and a **Check now** button.
Nothing installs without your confirmation there.

- **AppImage:** the app downloads the new AppImage next to the running one, verifies it against the release
  `SHA256SUMS`, keeps your current file as a rollback copy (`<name>.rollback-<version>`), replaces it, and
  asks before restarting. Delete the rollback copy yourself once the new version has run well.
- **.deb / .rpm:** rally never runs `sudo` itself. Settings → Updates shows a command to run in your terminal
  that downloads the package, verifies it against `SHA256SUMS`, then installs it with `apt`/`dnf`.
- The CLI and background service update separately with `rally upgrade` above.

## Uninstalling

```sh
rally uninstall --dry-run    # show what would go
rally uninstall              # asks first; --force skips the question
```

It removes the cache, stops the background service and its persistent terminals, runs the package manager's
uninstall command when rally came from one, and removes the `PATH` line the install script added. Session data,
configuration and state are kept.

It recognises how rally was installed from where its binary is: the install script (`~/.local/bin/rally`),
upstream's curl layout (`~/.opencode/bin/opencode`), a Homebrew cellar, a WinGet package, or the npm-style package
next to the executable. Anything else — a `cargo build`, say — is reported as an unknown method: the cache and the
service are still cleaned up, but the binary is yours to remove.

The `PATH` line is only touched for the installers. The install script's `# rally` block goes; `~/.local/bin` is
also a directory people add for their own tools, so a `PATH` line outside that block is left alone.

## Update checks in the TUI

The TUI looks for a newer release at most once a day. Upstream asks its update service every 10 minutes.

| Global config | Behaviour |
|---|---|
| (default) or `"autoupdate": "notify"` | Shows `/update to install vX` under the logo, like upstream |
| `"autoupdate": true` or `"update": "auto"` | Installs it on its own, but never restarts the service by itself |
| `"autoupdate": false`, or `OPENCODE_DISABLE_AUTOUPDATE=1` | No checks |

`/update` in the TUI checks and installs like `rally upgrade`, but leaves the service alone. Afterwards, run
`rally service restart` or `/restart`. Only a newer release counts (upstream offers any other version). A local build
never checks.

## Versions

`rally --version` prints rally's own version next to the upstream version it's compatible with:

```
rally v0.2.2+1a2b3c4 (opencode 2.2.5)
```

`0.2.2` is the release tag and `1a2b3c4` the commit. Providers, plugins and the background service see upstream
2.2.5 on the `latest` channel, so they treat rally like upstream. Local builds are described in
[BUILDING.md](BUILDING.md#version-numbers).
