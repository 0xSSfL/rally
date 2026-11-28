# Phase 69 — the terminal opens from the welcome screen and the leader moves to `ctrl+space`

Four user-reported TUI problems, one branch:

- **`ctrl+x n` did nothing in a fresh project.** `session.new` only navigated Home, which was a no-op there. It now admits and shows a real empty session via `App::new_blank_session()` (optimistic local row + background `session_create`, the same pattern as the first prompt).
- **`ctrl+x t` did nothing and typed a stray `t` into the composer.** `terminal.toggle` returned `false` without a session, so `on_key` fell through to text insertion. From Home it now creates a session first and opens the terminal; existing behavior with an active session (picker, toggle-close) is unchanged.
- **`ctrl+x left` could not return focus from a terminal, and `ctrl+x up` could not close it.** Phase 66 made a focused terminal own every key, including the leader, so the escape sequence never reached the app. `terminal_key` now still forwards the leader byte to the PTY but seeds a pane-originated pending sequence; only `pane.focus.left`, `terminal.close` and `terminal.toggle` may fire from that sequence. Every other follower goes back to the shell, so programs that bind `ctrl+x`/`ctrl+space` keep working.
- **The transcript spinner ("Running command…") froze on frame 0.** The two `draw_line_iter` calls in `app/view.rs` passed `SPINNER_FRAMES[0]` instead of the `SPINNER_GLYPH` placeholder, so the end-of-draw `replace_spinners` never saw a placeholder to replace. They now pass the placeholder and the current frame is applied at draw time; frame timing and layout caches are unchanged.

Also per user request: the built-in leader is now `ctrl+space` (was `ctrl+x`), and the leader+digit bindings (`session.quick_switch.1…9`, the `<leader>` half of `session.tab.select.1…10`) are unbound. `ctrl+1…9` / `ctrl+0` still select tabs, and `ctrl+tab` / `ctrl+shift+tab` still walk the rail's active chats. `AGENTS.md` gained a rule to verify TUI changes in a tmux PTY, noting that tmux rewrites `ctrl+tab` and can swallow `ctrl+space`.

Files changed: `crates/rally-tui/src/app/{commands,terminal,mod,input,view,tests,prefix_tests,terminal_tests,...}.rs`, `crates/rally-tui/src/keymap/{defs,mod}.rs`, new `crates/rally-tui/src/app/no_session_tests.rs`, `docs/KEYMAP.md`, `AGENTS.md`.

Tests run:

- `cargo test -p rally-tui --lib` — **759 passed, 0 failed, 5 ignored**. Includes the four `ctrl+tab` rail tests and the new no-session, terminal-escape, leader-digit and spinner-animation regressions.
- `TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast` — red only in `rally-codemode` (`stdlib_number` 1-ULP float mismatches; `upstream_replay` Date/timezone mismatch and a replay timeout) and in the load-sensitive `api::sse::live_tests::later_retries_wait_for_the_delay` (passes in isolation, 1.12 s). This branch changes no `rally-codemode` or `api/sse.rs` files. Both codemode failures were reproduced on untouched `main` at `23d89af`, so they are baseline/environmental, not introduced here.
