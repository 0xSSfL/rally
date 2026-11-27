# Phase 58 — rally names its own database

**Done.** rally's data directory has been its own since the port (`APP = "rally"`,
`~/.local/share/rally/`), but the *file* inside it was still `opencode.db`, and the log was
`opencode.log`. Both are rally's own files. They are now `rally.db` and `rally.log`, and the env
override is `RALLY_DB`. The schema is still upstream's, so sessions keep round-tripping; only the
names changed.

The old rule said the filename was a deliberate compatibility surface (`AGENTS.md`, `context.md`).
That conflated two different things: the **format** (upstream's schema, which we keep) and the
**name of our own file** (which was upstream's by inertia). The format rule stands. The name rule
is corrected here, in both documents, rather than quietly violated.

## What changed

**`crates/rally-util/src/global.rs`**

- `Global::database` picks the name through a new pure helper
  `database_name(channel, env_override, disabled)`, so the rules are testable without mutating
  process-global env (the workspace is edition 2024, where `set_var` is `unsafe`).
  - release channels (`latest`/`dev`/`beta`/`next`), `prod`, or the disable switch → `rally.db`
  - any other channel → `rally-<sanitized-channel>.db`
  - `RALLY_DB` overrides verbatim; `:memory:` still short-circuits, an absolute path is used as-is,
    a relative one joins onto the data dir.
- `Global::log_file` → `rally.log`, or `rally-<channel>.log` for the `local` channel.
- `OPENCODE_DB` and `OPENCODE_DISABLE_CHANNEL_DB` are **no longer read at all**. There is no
  fallback: an `OPENCODE_DB` in a user's environment now has no effect on rally.

**`crates/rally-storage/src/db.rs` — one-time adoption.** Renaming the file would otherwise strand
every existing session, and on this machine a stale `rally.db` from the app rally replaced (schema
`sessions`/`messages`/`parts`) would make `migrate::apply` bail with *"Database is not empty and has
no session table"* — rally would refuse to start.

`Database::open_in` now calls `adopt_legacy_database(path)` first, for any path that is not
`:memory:`. It derives the pre-rename name by swapping a leading `rally` for `opencode`
(`rally.db` → `opencode.db`, `rally-local.db` → `opencode-local.db`) and classifies what it finds:

| at `rally.db` | action |
|---|---|
| absent, or 0 bytes | adopt `opencode.db` if that one is a valid rally database |
| already rally's (`session`/`session_v2`) | nothing; this is the normal path after the first run |
| foreign (other tables) | rename to `rally.db.legacy-<timestamp>`, then adopt |
| zero tables | same as foreign — moving it aside is the only way not to lose it |
| not SQLite / unreadable | leave alone, let the normal open path report its own error |

A path whose file name does not start with `rally` (`dest.db`, `shared.db`, `:memory:`) returns
immediately, so tests and embedders are untouched. `-wal`/`-shm` siblings travel with the file in
both directions — a WAL left under the old name would be paired with whatever lands there next.

Three details that are load-bearing, each found while reviewing the first draft:

- `existing()` opens the file with a **5 s busy timeout**. Without it, a momentary lock on a live
  database (this machine's `opencode.db` has a 37 MB WAL) would classify as `Other`, silently skip
  adoption, and leave a fresh empty `rally.db` — the exact data loss the hook exists to prevent.
- Move-aside names are **probed until free** (`-1`, `-2`, …). `fs::rename` replaces its destination,
  so two foreign files moved within the same second would otherwise overwrite the first backup.
- The function **never deletes anything**. Every branch either renames or returns.

**`crates/rally-core/src/v1_import.rs`** — the pre-split V2 database is `rally-next.db` (was
`opencode-next.db`), and `default_next_path`'s in-memory guard reads `RALLY_DB`. The user-facing
error strings moved with it (`Incompatible rally-next.db: …`), which the TUI asserts on.

**Deliberately not renamed.** `~/.local/share/opencode/opencode.db` — another tool's data, read only
by the opt-in `rally session import-app` path (`rally-core/src/import.rs` `detect_sources_in`), which
is unchanged. Also unchanged: `docs/spec/`, `docs/UPGRADE-2.1.4.md`, `docs/PARITY.md`,
`docs/PORTING.md`, which describe upstream rather than rally, and `scripts/why-stopped.sh`, which
reads opencode's database on purpose.

## Files changed

- `crates/rally-util/src/global.rs` — `database_name` helper, `database`, `log_file`, docs, 4 tests.
- `crates/rally-storage/src/db.rs` — `sibling`, `rename_with_siblings`, `tables`, `enum Existing`,
  `existing`, `adopt_legacy_database`, and the call from `open_in`.
- `crates/rally-storage/tests/stored.rs` — `seed_session` extracted from `setup`; six temp paths
  `opencode.db` → `rally.db`; 3 new tests.
- `crates/rally-core/src/v1_import.rs` — `rally-next.db`, `RALLY_DB` guard, three message strings.
- `crates/rally-core/src/import.rs` — test destination paths only.
- `crates/rally-core/tests/v1_import.rs` — two temp paths.
- `crates/rally/tests/e2e.rs` — `debug paths` expects `rally.db` (both assertions).
- `crates/rally-tui/src/app/tests.rs` — the migration-error assertion expects `rally-next.db`.
- `AGENTS.md`, `context.md` — the data rule: `rally.db` is ours, the schema is upstream's, and the
  adoption behaviour is documented.
- `docs/STATE.md`, `docs/USAGE.md`, `crates/rally/README.md` — paths; `USAGE.md` had been pointing
  at `~/.local/share/opencode/log/opencode.log`, wrong twice over, and now says
  `~/.local/share/rally/log/rally.log`.
- `scripts/v1_import_diff.py` — sets both `RALLY_DB` and `OPENCODE_DB` on the one shared path,
  because one env dict drives both binaries.
- `scripts/parity/partrows.py` — same; `db_path()` prefers `RALLY_DB`.
- `scripts/rally-sandbox` — comment corrected.

## Tests

New:

- `rally-util`, `global::tests` — `release_channels_use_the_plain_name`,
  `non_release_channels_use_a_suffixed_name`, `disable_switch_forces_the_plain_name`,
  `env_override_wins_verbatim`.
- `rally-storage`, `tests/stored.rs` — `adopts_a_legacy_database`,
  `moves_a_foreign_rally_db_aside_and_adopts`, `leaves_a_valid_rally_db_alone`.

Results (each crate run on its own from the worktree, `TMPDIR=/var/tmp/rally-tmp`, no
`CARGO_TARGET_DIR`):

- `cargo test -p rally-util` — 31 lib + 3 `http_trust` passed, 0 failed.
- `cargo test -p rally-storage` — **49 passed, 0 failed** (the three new tests among them).
- `cargo test -p rally-core --test v1_import` — 7 passed; `cargo test -p rally-core --lib` — 248 passed.
- `cargo test -p rally --test e2e` — 9 passed, 0 failed.
- `cargo test -p rally-tui` — **702 passed, 0 failed, 5 ignored** on the standalone run (the perf
  test below is flaky between runs; see the table).
- `TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast` — 208 targets green, **5 targets
  failed**: `rally-backend local_providers`, `rally-codemode stdlib_number`,
  `rally-codemode upstream_replay`, `rally-core permission_always`, `rally-tui --lib`
  (`perf_frame_cost_independent_of_transcript_length`).

None of the five is this branch. The branch touches no file in any of those targets
(`git diff --stat main..feat/rally-db-name` over `rally-codemode/`, `local_providers.rs`,
`permission_always.rs`, `perf.rs` is empty), and each was run again to place it:

| target | alone, in this branch | on `main` | verdict |
|---|---|---|---|
| `local_providers` | **passes** | — | load flake in the parallel run |
| `permission_always` | **passes** | — | load flake in the parallel run |
| `stdlib_number` | fails (2 of 51 float cases) | **fails, same** | pre-existing |
| `upstream_replay` | fails (3 of 1802, same three) | **fails, same** | pre-existing |
| `perf_frame_cost…` | fails (59–73 ms vs a 40 ms budget) | **fails, same** | pre-existing; measures wall clock |

The two flakes are the ones a full parallel run creates: `local_providers` asserts the exact
event sequence `integration.updated, provider.updated, model.updated` and got the same three
events in a different order; `permission_always` unwrapped a permission id under load. Both pass
in isolation. `stdlib_number` and `upstream_replay` are JS float fidelity and replay timing, and
`perf_frame_cost` is a debug-build wall-clock budget — all three fail on `main` at HEAD
`112ae52` with no branch changes applied.

So: no regression from this branch, and the three pre-existing reds are recorded here rather than
silently ignored.

Nothing pushed and no PR opened until the human validates.
