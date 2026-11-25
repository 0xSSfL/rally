# Phase 52 — one build location and a fast profile

**Done.** The report: following `README.md`'s build instructions and launching `./target/release/rally`
showed old code. The cause was not a stale recipe but **two documented locations**: `README.md` and
`docs/BUILDING.md` build into the default `./target`, while `AGENTS.md` told agents to set
`CARGO_TARGET_DIR=$HOME/.cache/rally-target`. Both directories ended up holding a binary, so a
`--version` from the documented path could report an old build while a fresh one sat somewhere else.
On this machine `./target/release/rally` was five days old and reported `rally 0.1.0`.

The second complaint — "every small change needs a full build" — was `[profile.release]`'s
`lto = "fat"` with `codegen-units = 1`: the final link re-optimises the whole program on one thread,
so touching any file costs that link again and no cache can skip it.

- **One location.** `AGENTS.md` no longer recommends `CARGO_TARGET_DIR`. Build artifacts stay in the
  checkout's `./target`: one tree, one cache, no environment variable. Its stated reason (keep a
  ~340 MB debug build off a small tmpfs) did not apply — the checkout is on the real filesystem.
  The release step's "with `CARGO_TARGET_DIR` set … otherwise …" wording is now unconditional:
  `wt/<feature-name>/target/release/rally`, and "do not set `CARGO_TARGET_DIR`".
- **A profile to iterate with.** New `[profile.release-fast]` in `Cargo.toml` inheriting `release`
  with `lto = "thin"` and `codegen-units = 16`. `[profile.release]` is untouched, so releases are cut
  exactly as before.
- **Docs that match.** `README.md`'s quick start now leads with `cargo build -p rally` /
  `./target/debug/rally` and states the release build is for a binary you ship. `docs/BUILDING.md`
  gains "Which build to run": a table of the three profiles, their binary paths and what each is for,
  the fact that a first build of any profile is slow and later ones are not, why a second
  `CARGO_TARGET_DIR` is a cold cache, and why a worktree has its own `./target` by construction.

Files: `AGENTS.md` (running the tests, release step), `README.md` (build from source),
`docs/BUILDING.md` ("Which build to run"), `Cargo.toml` (`[profile.release-fast]`), `PHASES.md`.

Cleanup done on the same machine, outside the repo: the stale duplicate cache
`~/.cache/rally-target` (its one good binary moved to `./target/release/rally` first), a throwaway
`~/.cache/rally-audit`, the Nov 20 `./target/debug/rally`, and both profile directories under
`./target` whose `deps/` and `.fingerprint/` had been removed — those held no reusable artifacts, so
they were rebuilt rather than kept.

Tests run:
- `cargo build --profile release-fast -p rally` — the manifest accepts the new profile (the build
  starts compiling dependencies rather than failing on the profile). Not timed to completion: the
  machine was simultaneously running a full `--release` link on 7.4 GB of RAM and the timing would
  have measured swap, not the profile.
- No test-suite run: `Cargo.toml` gains a profile only and `[profile.release]` is unchanged, so
  nothing the suite covers is affected.
