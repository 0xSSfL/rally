# Phase 107 — Scratch lives in the cache dir

## What was done

`Global::tmp` used to be `std::env::temp_dir().join("rally")` — `/tmp/rally` on a
Linux box with no `TMPDIR` set. That path is what the environment note tells a
model to use for scratch files ("Prefer {tmp} over generic system temporary
directories…"), what `rally serve` exposes as `paths.tmp`, and where generated
images are written.

It now defaults to `$XDG_CACHE_HOME/rally/tmp` (`~/.cache/rally/tmp`), a
directory rally already owns. Reasons:

- `/tmp` is shared with every other application; a collision there is another
  app's file, not rally's.
- `/tmp` may be a small tmpfs and is wiped on reboot; a long session can lose
  work it was told was safe.
- rally's XDG directories are the project's rule (`crates/rally-util/src/global.rs`,
  `APP = "rally"`), so scratch belongs with them.

An explicit `TMPDIR` still wins (`$TMPDIR/rally`), so tests and sandboxes that
redirect temp keep their isolation.

## Files changed

- `crates/rally-util/src/global.rs` — the `tmp` default in `Global::resolve`.

## Tests run

`TMPDIR=/var/tmp/rally-tmp cargo test -p rally-util`

- 38 passed, 0 failed (unit tests)
- 3 passed, 0 failed (integration)
- 0 doc-tests

## Notes

Documents was rejected as a home for this: it is where a user keeps files,
not where a process drops scratch output. `.cache` is the XDG place for data
that may be regenerated or discarded.
