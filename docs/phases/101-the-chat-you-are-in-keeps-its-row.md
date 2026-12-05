# Phase 101 — the chat you are in keeps its row

Multi-environment tabs, M6 (`plan/control-plane/multi-env-tabs.md`). The second half of the
complaint the whole effort started from.

## What was done

Opening a chat marks it viewed on its server, so on the next poll it is neither busy nor unread —
and the rail dropped the row **while the user was sitting in that chat**. The retention rule now has
one more reason to keep a row: it is the chat this app is routed to right now.

- **`App::is_open_chat(chat)`** compares both halves of the address — the machine and the id — so a
  peer's session id can never keep this machine's row, or another peer's. A local group carries an
  empty machine id, which is `None` on the chat, and matches when the route's host is the focused
  host (which is the connected machine, whatever it is after a focus change).
- **The clause is one chat wide.** A read chat you are *not* in still leaves the rail — that is the
  guard against the rail becoming a tab list.
- **A new turn still reads as news.** `updated` moving stops `rail_dismissed`'s `seen` matching, so
  the existing `unread` term draws it back; nothing was re-implemented for that.
- **`rail_memory_for` is untouched**, and says so: memory means "drawn because it was active". The
  focused chat is drawn for a different reason.

## Files changed

- `crates/rally-tui/src/app/fleet.rs` — `App::is_open_chat`; the fourth term in `rail_groups_with`; the comment on `rail_memory_for`.
- `crates/rally-tui/src/app/host_tests.rs` — five M6 tests (focused row on both machines, an unfocused read chat has none, leaving drops it, a new turn is news, and the helper on its own incl. id collisions).
- `crates/rally-tui/src/app/fleet_tests.rs` — three tests that encoded the pre-M6 behaviour re-pinned: opening a chat now keeps its row (memory is still released), an empty rail means no focused chat, and the cursor-clamp test leaves the chat first.

## Tests

- `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui -- --test-threads=1` — **882 passed, 0
  failed, 5 ignored, EXIT=0** (877 + 5).
- `TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast` — **4024 passed, 0 failed,
  EXIT=0**.

The new clause is proven to bite: removing `|| self.is_open_chat(c)` fails
`the_focused_chat_keeps_its_row_while_it_is_read` with `left: [], right: ["ses_local"]`.

## Live proof

Release binary in tmux against the real fleet. Opened `RALLY / Subagents` — a chat the database
reports as `busy? False, read? True` (`idle == viewed`, i.e. exactly the state that used to drop the
row) — and the rail drew it under `this machine` with the idle `·` dot, i.e. kept without being news.
`ctrl+space n` then routed Home and the row disappeared, leaving "nothing running". No session was
created and none was deleted.

**Not verified live**, and covered by unit tests only:

- A **new turn** arriving in the focused chat drawing back as news. Running one for real needs a
  provider call and a session to clean up; the idle read state was the one that caused the defect.
- The **remote** half of the focused-row case: no `scraping` chat was active under the real
  `time.busy > time.idle` rule during the run, so only the local case was driven end to end.

Both are asserted in `app/host_tests.rs` (`a_new_turn_in_the_focused_chat_is_news_again`,
`the_focused_chat_keeps_its_row_while_it_is_read`'s peer half).
