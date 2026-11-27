# Phase 65 — the release pipeline exists at last

`docs/INSTALL.md` and `docs/BUILDING.md` had described a GitHub Actions release
pipeline for a while. There was no `.github/` directory in the repository at all
— not on `main`, not anywhere in history. The docs were a specification with no
implementation behind it, and `README.md` claimed CI across macOS, Windows and
Linux ARM that had never run once.

This phase adds the workflows, and the one helper script they share, so the
documented install path (`scripts/install.sh`, `rally upgrade`) has something to
download.

## What was built

### `.github/workflows/ci.yml`

- `test` on `ubuntu-22.04`: `cargo test --workspace --no-fail-fast`, the same
  suite the repository's own rules require before a change lands.
- `check` on a matrix of `macos-15` and `windows-2025`:
  `cargo check --workspace --all-targets`. Compile-check only — the suite is
  Linux-only, by decision, because the cross-platform jobs exist to catch
  platform-gated compile errors (`#[cfg(unix)]`, path handling), not to re-run
  a large test suite twice on slow runners.

### `.github/workflows/release.yml`

`setup` → `verify` → `web-ui` → `build` → `publish`, triggered by a `v*` tag push
or `workflow_dispatch` with a tag input.

- `setup` resolves the tag, strips the `v`, decides whether the tag is a
  prerelease (any `-` in it), and records the short SHA.
- `verify` runs the workspace suite again on the tagged commit. A release is not
  published from code that has not passed its tests: `rally upgrade` installs
  binaries automatically, so a broken release reaches users without them asking.
- `web-ui` builds the embedded web UI from the pinned upstream checkout. It is
  `continue-on-error`, because the UI archive is an enhancement — a failure
  there should not block a release of the agent itself.
- `build` is a four-row matrix: `linux-x64`, `linux-arm64` (cross-compiled with
  cargo-zigbuild at glibc 2.35), `darwin-arm64`, `windows-x64`. Each row packs
  with `scripts/release-package.py` and verifies the archive it just made.
- `publish` creates the release with `gh release create` and uploads every
  archive plus `SHA256SUMS` with `--clobber`, so a re-run of the same tag
  replaces assets instead of failing. Releases are never drafts —
  `scripts/install.sh` follows the `releases/latest` redirect, and that redirect
  ignores drafts, so a draft release would be invisible to the installer.
  `--generate-notes` fills the body; `--prerelease` is set for tags containing
  `-`.
- The last step of `publish` starts `release-glibc2.17.yml` with
  `gh workflow run`, passing the tag and this run's id.

### `.github/workflows/release-glibc2.17.yml`

`workflow_dispatch` only, with a required `tag` input and an optional `run_id`.
It builds `linux-x64-glibc2.17` and `linux-arm64-glibc2.17` with zigbuild at
glibc 2.17, checks the built binary's required glibc symbol floor with `readelf`,
downloads the other four archives from the run that invoked it, and merges the
two new checksums into the existing `SHA256SUMS` so the file ends with six
sorted entries.

Two details that are easy to get wrong and are handled here:

- **`RALLY_RELEASE_PLATFORM` must be exported at build time.** `crates/rally/src/release.rs`
  bakes `PLATFORM` into the binary from that variable, and `rally upgrade` uses
  it to decide which archive to fetch. A 2.17 build that inherits the default
  would identify itself as `linux-x64` and get swapped for a 2.35 archive on the
  next upgrade.
- **Every job that downloads another run's artifact names `actions:`
  explicitly** in its `permissions` block. A `contents`-only block sets every
  other scope to `none`, and the artifact download 403s.

### `scripts/release-package.py`

One file owns the archive layout, so the workflow cannot drift from what the
consumers parse: `pack`, `verify`, and `sums [--merge]`, stdlib only.

The layout is fixed by code that already exists and cannot be changed casually:

- `crates/rally/src/release.rs` — `archive_name()` and `binary_entry()` define
  `rally-<tag>-<platform>.tar.gz` (`.zip` for windows) containing
  `rally-<tag>-<platform>/rally` (`rally.exe`).
- `crates/rally-persistent-pty/src/binary.rs` — `tar_entries()` strips one
  leading `./`, so the member must be stored without one.
- `crates/rally-plugin/src/zip.rs` — `extract()` accepts methods 0 and 8 only,
  matches the entry name exactly, and reads sizes from the central directory.
  No ZIP64.

Verified locally against those three consumers: all six archives pack and verify,
the tar member is `rally-v1.2.3-<platform>/rally` with type `b'0'` and mode
`0o755`, the zip entry is `rally-v1.2.3-windows-x64/rally.exe` with method 8 and
extattr `0o755`, and `SHA256SUMS` holds six sorted entries.

## Decisions worth keeping

- **The suite gates the release.** `rally upgrade` is automatic, so an untested
  release is a broken release delivered silently.
- **Releases are never drafts**, for the `releases/latest` reason above.
- **Runner labels are pinned, never `-latest`.** `macos-15` is Apple silicon
  (`macos-14` is deprecated and x64-only). `windows-2025` is named explicitly
  because `windows-latest` now means Server 2025 — a moving label would silently
  change the compiler for a rebuild of the same tag.
- **`linux-arm64` is cross-compiled at glibc 2.35** rather than run on
  `ubuntu-22.04-arm`, which is deprecated.
- **The glibc 2.17 workflow is started by `gh workflow run`**, not a
  `workflow_run` trigger. For a manually dispatched Release run,
  `workflow_run.head_branch` is the default branch rather than the tag, which
  broke the documented rebuild path. Passing the tag and run id explicitly works
  for both tag pushes and dispatches.
- **`ubuntu-22.04` is on a clock.** It is deprecated (announced 2026-09-17) and
  retires 2027-04-17, with brownouts in March–April 2027. Recorded in
  `docs/BUILDING.md` so the Linux jobs get a `container: ubuntu:22.04` or a
  zigbuild 2.35 plan before then.

## Files changed

- `.github/workflows/ci.yml` (new)
- `.github/workflows/release.yml` (new)
- `.github/workflows/release-glibc2.17.yml` (new)
- `scripts/release-package.py` (new)
- `README.md` — removed the false CI claim, replaced with what actually runs.
- `docs/BUILDING.md` — Releases section rewritten around the real workflows;
  CI paragraph; "Packing a release by hand"; the `ubuntu-22.04` retirement
  bullet; requirements row corrected from "Rust 1.99" to the current stable
  release, which is what `dtolnay/rust-toolchain@stable` installs.
- `docs/COMPATIBILITY.md` — Platforms row CI claim corrected.
- `docs/STATE.md` — dated session entry appended (history above it left intact).

## Tests

No Rust code changed on this branch, so the workspace suite has nothing to say
about it — it validates the base commit, which `origin/main` already covers. The
verification that applies:

- All three workflow files parse as YAML; job graphs, `needs`, triggers,
  `permissions` and runner labels checked.
- `scripts/release-package.py` exercised end to end: `pack` and `verify` for all
  six platform/version combinations, `sums --merge` producing six sorted entries.
- Archive layout checked against the three real consumers named above, including
  a throwaway re-implementation of `tar_entries()` and `zip::extract()` reading
  the produced archives.

Not yet verified, and the honest limit of this phase: **no workflow has actually
executed.** There is no docker, `act`, `actionlint` or `shellcheck` on the
machine that wrote this, and no tag has been pushed. The first real run is the
real test — a `workflow_dispatch` of `Release` against a tag is the cheapest way
to find out.

Nothing was tagged, pushed or released by this phase. The version is the human's
to choose.

## Follow-up: hardened after comparing with `ocd`

Reviewing the sibling `ocd` project's workflows (`test.yml`, `release.yml`,
`release-glibc2.17.yml`, `plugin-host.yml`) surfaced four things this branch did
worse. All four are fixed here:

- **`--locked` everywhere.** Every `cargo test`, `cargo check`, `cargo build`
  and `cargo zigbuild` invocation now passes `--locked`. `Cargo.lock` is
  committed; without the flag CI re-resolves dependencies, so a yanked or
  freshly published crate can change the tree between the test run and the
  release built from the same commit.
- **`permissions: contents: read` on `ci.yml`.** It had no `permissions` block
  at all, so it inherited the repository default, which may be `write-all`. A
  workflow that only reads should say so.
- **`timeout-minutes` on every job.** Previously none, so a hung test or a stuck
  `gh release` would run to GitHub's 6-hour default. Now: 240 for a test suite,
  120 for a compile check or glibc build, 90 for a release build row, 45 for the
  web UI, 20 for publish, 10 for setup.
- **Pinned `RUST_VERSION: "1.100.0"` instead of `stable`.** Rebuilding an old tag
  with a newer compiler is not a reproducible rebuild. The version is in each
  workflow's `env` and `docs/BUILDING.md` records it.

Deliberately not copied from `ocd`:

- **`workflow_run` + `run-name` for the glibc handoff.** `ocd` reads the tag back
  out of `github.event.workflow_run.display_title` (`"Release v1.2.3"`). That is
  simpler and needs no `actions: write`, but it makes the tag a substring of a
  display string. Passing `tag` and `run_id` explicitly as inputs keeps the tag a
  real parameter; the cost is `actions: write` on `publish`, which is already
  there for `gh workflow run`.
- **`objdump -T` instead of `readelf`** for the glibc symbol floor. Equivalent;
  not worth churning working code.
- **`ubuntu-22.04-arm` runners.** Deprecated. The `linux-arm64` rows here
  cross-compile with zigbuild instead.

Two things `ocd` has that this branch does not, recorded here rather than
silently skipped:
- **`plugin-host.yml`** rebuilds the committed plugin-host bundle from its
  pinned upstream commit and fails if it differs. `rally` has the same committed
  `crates/rally-plugin/host/dist/host.js` and no such check, so a stale bundle
  can ship unnoticed. A separate change, not this PR.
- **`.github/ci-annotate.sh`** turns a failed test log into per-binary and
  per-test annotations readable without opening the log. `docs/STATE.md`'s
  2026-11-09 entries already describe this script as if it existed; it never
  did. A separate change.


## First real run: the Linux job hit the disk

The first pull request run answered the question this phase could not: macOS and
Windows passed, and the Linux test job failed in 7m45s. It was not a test
failure:

```
collect2: fatal error: ld terminated with signal 7 [Bus error], core dumped
error: could not compile `rally-core` (test "credential_legacy")
```

`lld` died with SIGBUS while linking. That is the runner running out of disk,
not a defect in the code: a debug build of this workspace is about 15 GB of
`./target` (measured locally), and `ubuntu-22.04` leaves roughly 14 GB free.

Fix: a "Free disk space" step at the start of both jobs that run the suite
(`ci.yml`'s `test` and `release.yml`'s `verify`) removes toolchains a Rust test
run does not need — the Android SDK, .NET, GHC, CodeQL, Boost, the global
`node_modules` — and runs `apt-get clean`, reclaiming roughly 20 GB. The step is
fail-soft (`|| true`) so an image that has already dropped a path still passes,
and it prints `df -h /` before and after so the next person can see the headroom.

Worth noting for the next change: `Swatinem/rust-cache` does not help here. It
caches the dependency build, but `rally-core`'s own test binaries are what filled
the disk, and those are built fresh.
