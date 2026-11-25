# Phase 23 — Fix environment check (fast SSH, instant startup)

**Done.**

- Root cause: `ssh_args()` returned only flags (`["-p", …, "user@host"]`)
  but every caller ran it as `Command::new(&argv[0])` — so `"-p"` was executed
  as the program and every remote environment check failed. `ssh_args()` now
  includes `"ssh"` as element 0 (all callers and its unit test updated).
- `src/environment.rs`: added `fast_ssh_args()` — inserts `BatchMode=yes` and
  `ConnectTimeout=5` for the one-shot checks; raised the check bound to 6 s.
  Added tests for the fast args and an ignored live-`scraping` check.
- `src/app.rs`: environment checks now run on a background thread while the
  TUI draws instantly with an animated `checking environments` splash
  (`StartupStep::Checking`, `Startup::frame`/`rx`/`notice`). `update()` drains
  the result; if nothing is online it falls back to local-only with a notice,
  otherwise it shows the online hosts and defers chat detection to just those.
  Detected chats load their real transcript on first focus.
- `src/chat.rs`: `load_transcript()` parses `opencode session export` so opening
  a detected chat shows its messages instead of a blank pane.
- `src/ui.rs`: renders the checking splash/animation and the no-online notice.
- `src/app.rs`: `j`/`k` navigate the login/wizard/model pickers; `ctrl+j`/`ctrl+k`
  cycle session focus.
- `AGENTS.md`: clarified that work stays local until the human validates the
  release binary, then commit → push → PR → merge.
- `tests/login_smoke.rs` (new): pty test — real binary shows the logo + splash
  quickly and the online environments; `tests/startup_tests.rs` adds a j/k
  navigation test; `tests/ui_tests.rs` hint assertion synced.
- Tests: `cargo test` — 60 passing, 2 ignored (live SSH host, live opencode
  catalog). Release build clean.
