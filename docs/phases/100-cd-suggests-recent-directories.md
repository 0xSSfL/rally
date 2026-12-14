# Phase 100 — `/cd ` suggests recently used directories

## What was done

`/cd ` autocomplete listed only subdirectories of the current working directory,
so re-entering a directory used earlier meant typing its full path. The
directory argument now offers an MRU list of previously changed-to directories
first, before the filesystem listing.

- **Persistence.** `RecentDirs` (`crates/rally-tui/src/state/mod.rs`) keeps the
  list in `<state>/recent-directories.jsonl`: one canonical absolute path per
  line as a JSON string, most recent first, deduplicated, capped at
  `MAX_RECENT_DIRS` (20). `touch` moves a directory to the front and rewrites
  the file; `load` reads it back, dropping unparseable lines and cutting an
  oversized file to the newest 20.
- **Only successful changes are recorded.** In `change_directory`
  (`crates/rally-tui/src/app/commands.rs`) the session path touches the list in
  the `session_move` `Ok` callback and the no-session path in the
  `location_get` `Ok` callback. Errors only toast, as before.
- **Autocomplete.** When `/cd ` opens (`open_autocomplete`'s `"directory"`
  arm), matching recents are pushed immediately, in MRU order, excluding the
  current directory. The filesystem listing then follows from `file_list`,
  with entries that are already shown as a recent filtered out. A recent row
  has `display` = `~`-shortened path with a trailing `/` and `value` = the
  absolute path with a trailing `/`, so `Tab` keeps completing inside it while
  `change_directory` resolves it directly. Filtering is a case-insensitive
  substring match against both the shown `~` form and the raw path, so `alp`,
  `WORK/B`, `~/no` and `/work/al` all find their entries. The listing's own
  behaviour (dot directories hidden until the leaf starts with a dot, leaf
  prefix matching) is unchanged.

## Files changed

- `crates/rally-tui/src/state/mod.rs` — `RecentDirs`, `MAX_RECENT_DIRS`,
  `RECENT_DIRS_FILE`, module doc, unit tests.
- `crates/rally-tui/src/app/mod.rs` — `App::recent_dirs`, loaded from the state
  directory.
- `crates/rally-tui/src/app/tests.rs` — the test app isolates `recent_dirs`.
- `crates/rally-tui/src/app/input.rs` — recent rows in the `/cd ` autocomplete,
  helpers (`split_dir_query`, `canon_dir`, `display_dir`,
  `recent_directory_items`, `listed_dir_path`, `directory_rows`) and unit tests.
- `crates/rally-tui/src/app/commands.rs` — record on success only, plus tests
  against a mock server for both paths (session / no session) and both
  outcomes (success / failure).

## Tests run

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui --lib` from the worktree:

```
test result: ok. 905 passed; 0 failed; 5 ignored; 0 measured; 0 filtered out; finished in 669.37s
```

The new tests also ran on their own:

- `cargo test -p rally-tui --lib cd` → 8 passed, 0 failed
  (`cd_autocomplete_*` × 4, `recent_dir_tests::*` × 4).
- `cargo test -p rally-tui --lib recent_directories` → 3 passed, 0 failed
  (the two `RecentDirs` tests plus the autocomplete ordering test).
