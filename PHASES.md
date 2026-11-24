# Rally — Phase Log

Rally: one fast app for all your coding agents (Rust + ratatui TUI).

This file tracks the project's progress phase by phase, so any future
session can pick up exactly where we left off.

## How to continue

1. `cd rally` (repo: https://github.com/0xSSfL/rally, branch `main`)
2. `cat AGENTS.md` — rules for working on this project (worktrees,
   phase-per-functionality, one PR per feature)
3. `cat context.md` — full project context: original vision, design
   decisions, status, key files, roadmap
4. `git pull` (if there are remote changes)
5. Pick a phase from `PHASES.md`
6. Run tests: `cargo test`
7. Build and run: `cargo build --release && ./target/release/rally`

Config lives in `~/.config/rally/` (not in the repo).

Everything we work on stays documented in the repo — see the phase log
(`PHASES.md`), the workflow rules (`AGENTS.md`) and the user docs
(`README.md`) — so the project can be continued from any machine or place.

---

## Phase 0 — Planning & scaffolding

**Done.**

- Decided: TUI (not GUI), Rust + ratatui, started in `~/Work/rally`.
- Design: providers are either `cli` (a command run in a pty, ssh-able) or
  `api` (OpenAI-compatible HTTP chat in-app). Machines come from
  `~/.ssh/config`. Built-in providers: opencode, codex, claude.
- Environment: cargo 1.100, Node 22 (unused), dwm running; claude/codex/opencode
  exist locally (spawning them from the TUI works — we saw the live OpenCode
  pane render).

## Phase 1 — Core model, config, machines

**Done.**

- `src/models.rs`: `Provider` (Cli{command,env} | Api{base_url, api_key_env,
  model}), `Machine` (Local | Ssh), `SessionSpec`, `Session` runtime,
  `SessionStatus` (Running/Idle/Failed/Disconnected).
- `src/ssh_config.rs`: parse `~/.ssh/config` → machines (scrap, scraping,
  zsync, AI, vocallremote-*, ...).
- `src/providers.rs`: built-ins + user `providers.json` merge.
- `src/config.rs`: `~/.config/rally/{rally.json, providers.json,
  machines.json}`; default sessions = local CLI sessions for opencode/codex/claude.
- Tests: config roundtrip, providers merge, ssh parsing, ssh→machines mapping.

## Phase 2 — Local CLI sessions (pty + emulation)

**Done.**

- `src/pty_session.rs`: `spawn_cli_session` — portable-pty, reader thread,
  vt100 emulator (2000-row scrollback), writer, master for resize.
- Remote sessions spawn `ssh -tt host 'cd <cwd>; exec <cmd>'`.
- UI renders the terminal bottom-aligned; typing goes to the pane.
- Tests: shell quoting, ssh args, remote command building, pty spawn +
  screen readback ("rally-ok"), exit-status polling, missing-binary failure.

## Phase 3 — API backend (OpenAI-compatible)

**Done.**

- `src/api.rs`: `stream_chat` — POST `{base_url}/chat/completions`, SSE
  streaming (`data:` parsing, `[DONE]`, SSE error extraction), non-SSE JSON
  fallback, bearer auth from env.
- API sessions in the app: composer chat (`› text` + Enter), log of
  user/assistant messages, status Running/Idle/Failed.
- API key read from environment (`api_key_env`) — rally never stores keys.

## Phase 4 — TUI core

**Done.**

- `src/app.rs`: session state, focus cycling (Tab/Shift+Tab), key routing
  (Cli → pane bytes; Api → composer), new-session wizard
  (Machine → Provider → Cwd → Confirm), create/close sessions, persists
  `rally.json`, kills CLI children on quit.
- `src/ui.rs`: sidebar (sessions, focus highlight, status icons), main pane
  (terminal emulation or chat log + composer), status bar, wizard overlay.
- `src/tui.rs`: raw mode + event loop (25ms poll), resize handling.
- `src/main.rs`: TUI + `--list`, `--providers`, `--machines`, `--version`.
- Smoke tested: TUI draws; live OpenCode pane renders; `ctrl+q` quits;
  children killed on shutdown; wizard flow creates sessions.

## Phase 5 — Polish + first GitHub push

**Done.**

- Fixed: Enter on CLI pane now reaches the pane.
- Quit rules: `ctrl+q` always; `q` quits when nothing is focused.
- Spawn failure shows the error message in the pane area.
- Example `providers.json` written on first run ("gpt" API provider +
  "my-editor" CLI provider example).
- `cargo test`: 22 passing (6 unit + 16 integration).
- Pushed to https://github.com/0xSSfL/rally (private, branch `main`).

## Phase 6 — Agent workflow: AGENTS.md (rules + this work)

**Done.**

- Added `AGENTS.md` — project overview, setup, and the workflow rules:
  - **Worktree rule:** before making changes, create a worktree inside the
    project (`git worktree add wt/<feature> -b feat/<feature>`) and work in
    `wt/<feature>`; `wt/` dirs are ignored (`.gitignore`).
  - **Phase rule:** when a functionality is finished — `cargo test` all
    pass → add a full completed phase entry to `PHASES.md` (next free phase
    number, name, what was done, files changed, tests done) → commit → push
    → `gh pr create` (one PR per feature).
  - **Continuity rule:** everything that matters stays documented in the
    repo — the phase log (`PHASES.md`), workflow rules (`AGENTS.md`), user
    docs (`README.md`) — so the project continues from any machine or place.
- Updated "How to continue" in `PHASES.md` to mention `AGENTS.md` first.
- Added `/wt/` to `.gitignore`.
- Tests: `cargo test` — 22 passing (same as Phase 5: 6 unit + 4 app + 5
  config + 3 pty + 4 ssh_config).

## Phase 7 — Import opencode.json providers (API providers from opencode)

**Done.**

- `src/providers.rs`: `import_opencode_providers_from_text` — parse the
  opencode provider map (`~/.config/opencode/opencode.json`): entries with
  `settings.baseURL` + env var (`env[0]`) become rally API providers
  (`ProviderKind::Api`). Model = `settings.model` or first of `models`
  keys. Providers without env/baseURL/model are skipped.
- `src/providers.rs`: `import_opencode_providers` — reads the file.
- `src/config.rs`: `Rally::load_at` merges imported providers; rally's own
  `providers.json` still wins on id conflicts.
- Tests: `providers.rs` unit tests — parser: imports (baseURL+env+model),
  skips (no env / no baseURL / no model / invalid JSON / empty).
- Tests: `cargo test` — 24 passing (8 unit + 4 app + 5 config + 3 pty +
  4 ssh_config).
- Note: rally calls `<base_url>/chat/completions`; opencode's baseURLs are
  OpenAI-compatible, so they work as-is.

## Phase 8 — context.md — Full context doc, linked from AGENTS.md

**Done.**

- Added `context.md` — the full picture: original vision (user's words),
  design decisions, current status (per PHASES.md), key files, and how to
  continue.
- `AGENTS.md` links to it first: "read `context.md` — full context,
  read it before starting."
- `PHASES.md` "How to continue" mentions `context.md` (step 3).

## Phase 9 — Remote API sessions (API chats run on SSH machines)

**Done.**

- `src/api.rs`: `stream_chat` takes an `emit: impl FnMut(ApiChunk)` callback
  instead of a channel; added `run_api_relay(base_url, model, key_env)` —
  the relay used on machines (reads one message per line from stdin,
  runs the chat on the machine, prints streamed tokens to stdout).
- `src/pty_session.rs`: extracted `spawn_in_pty(argv, cwd, env, label)`;
  added `spawn_remote_api_session(ssh, api_config)` — spawns
  `ssh -T host rally api-relay --base-url <base_url> --model <model>
  --key-env <api_key_env>`.
- `src/app.rs`: `create_session` / `load_runtime_sessions` — a session is
  a remote API session when `provider.kind == Api && !machine.is_local()`;
  keys route to the ssh pane (the relay); status = process status.
- `src/main.rs`: `rally api-relay` subcommand (usage: `--base-url`,
  `--model`, `--key-env`).
- Tests: same suite (24 passing).
- Functional check: against a mock OpenAI-compatible server —
  `rally api-relay --base-url http://127.0.0.1:8123/v1 --model m --key-env
  FAKE_TEST_KEY` streamed the SSE reply ("hi from relay") back from the
  server.
- Note: rally must be installed on the machine (it runs there); the key
  env var must exist on the machine (the HTTP call happens there).

## Phase 10 — Docs sync

**Done.**

- Corrected stale docs: test count 22 → 24 in `AGENTS.md`, main checkout
  path `~/Work/rally` → `~/work/personal/rally`, and `context.md` status
  (Phases 0–10 done).
- Pruned the roadmap: removed "Remote API sessions" (Phase 9) and
  "Import opencode.json providers" (Phase 7), which were already shipped.
- Added `docs/superpowers/plans/2026-11-20-rally-phases-10-16.md` — the
  implementation plan for the remaining phases.
- Tests: `cargo test` — 24 passing (8 unit + 4 app + 5 config + 3 pty +
  4 ssh_config).

## Phase 11 — Remote shell environment (agents on servers)

**Done.**

- `src/pty_session.rs`: remote CLI sessions now run through a login shell:
  `ssh host "bash -lc '<cd …; exec cmd>'"`. Previously `ssh host
  'cd …; exec cmd'` ran a non-interactive, non-login shell, so `~/.profile`
  was not sourced and agents installed in `~/.local/bin` /
  `~/.opencode/bin` were "not found" (reproduced on `scraping`:
  `exec: codex: not found`; with `bash -lc` it resolves and runs).
- Note: shell functions/aliases from `.bashrc` are not loaded; put extra
  flags in the provider `command` explicitly.
- Tests: `cargo test` — 25 passing (9 unit + 4 app + 5 config + 3 pty +
  4 ssh_config).
- Verified on `scraping` inside a real pty: `codex --version` and
  `opencode --version` both work through the exact command rally builds.


## Phase 12 — Session rename

**Done.**

- `src/app.rs`: `Mode::Rename(RenameState { index, buffer })`; `ctrl+r` opens
  rename for the focused session (prefills with the current name); typing
  appends (max 60 chars), backspace deletes, Enter commits, Esc cancels.
  `commit_rename` trims the name, rejects empty, updates `spec.name`,
  rebuilds `rally.sessions`, and saves `rally.json`.
- `src/ui.rs`: centered rename overlay ("rename session — enter save ·
  esc cancel"); sidebar footer adds `ctrl+r rename`.
- `README.md`: keys table + feature line mention `ctrl+r`.
- `tests/rename_tests.rs`: 3 tests (prefill+commit persists via
  `Rally::load_at`, esc cancels, empty name rejected).
- Tests: `cargo test` — 28 passing (25 + 3).

## Phase 13 — Scrollback navigation

**Done.**

- `src/models.rs`: `CliState.scrollback` — the vt100 scrollback offset; 0 =
  live view.
- `src/app.rs`: `pgup`/`pgdn` in `normal_key` (page = term height − 2, min 1);
  any other key returns to the live view when scrolled; `pub fn clamp_scrollback`;
  `scroll_focused`, `reset_scrollback`.
- `src/pty_session.rs`: new `CliState` literals initialize `scrollback: 0`.
- `src/ui.rs`: status bar shows `scrollback +N` in yellow when scrolled.
- `README.md`: `pgup`/`pgdn` keys row.
- `tests/scrollback_tests.rs`: 2 tests (clamp math; PageUp scrolls, typing resets).
- Tests: `cargo test` — 30 passing (28 + 2).

## Phase 14 — Model catalog + picker (rally-style)

**Done.**

- New `src/catalog.rs` — rally's model catalog: `ModelInfo`
  (`id`, `name`, `provider`, `description`), a `Default` choice meaning "use the
  model configured in the CLI", 5-minute TTL, stale-while-revalidate, 30-second
  retry after failure, bounded `opencode models` discovery (metadata only).
  `all_models()` gives one flat list across every provider.
- `src/models.rs`: `SessionSpec.model: Option<String>` — per-chat override,
  backwards-compatible with existing `rally.json`.
- `src/app.rs`: `ctrl+p` model picker (one list for all providers); wizard now
  has a **model** step (machine → agent → model → cwd); picking a model persists
  it and respawns the focused CLI session so the override takes effect.
- `src/pty_session.rs`: applies the override per run — `OPENCODE_CONFIG_CONTENT`
  for opencode (never edits the user's config), `--model` for codex/claude.
- `src/ui.rs`: sidebar shows the chat's model; wizard model step; centered
  model picker overlay; sidebar hints split so they fit 30 columns.
- `tests/model_tests.rs`: 5 tests (catalog/default, real opencode discovery
  ignored smoke test, config roundtrip, ctrl+p switch + persistence, render).
- Tests: `cargo test` — 35 passing (30 + 5).
- Live check: `opencode models` discovery returned 17 models.

## Phase 15 — Chat orchestration loop (opencode turns)

**Done.**

- `src/chat.rs` — rally-style process-per-turn: `opencode run -s <ses-id>
  -m <model> <message>`, streamed chunks, session id for resume.
- `SessionRuntime::Chat` + `ChatState` (transcript, `reply`, `busy`, `rx`);
  `Session::is_chat()` / `chat()` / `chat_mut()`.
- `App::send_chat_message(i, msg)`; Enter in a chat composer sends a turn
  (busy flag gates repeats); Backspace/Char composer edits only chat sessions.
- `App::update()` drains the turn channel: token → `reply`, `Done` → push
  assistant message + status Idle, `Failed` → system error + status Failed.
- New session ids are `ses_*` so they can be passed to `opencode run -s`.
- `tests/chat_tests.rs` — 1 live turn test (verified: turn runs and drains;
  model may be unavailable in this environment, the loop is what is asserted).
- Tests: `cargo test` — 36 passing, 1 ignored (real opencode smoke).
- Live check: `opencode run` exits 0/1 as expected; `opencode models` returned
  17 models earlier (catalog smoke).

## Phase 16 — Fix error rendering (short errors, no PATH dump)

**Done.**

- `src/pty_session.rs`: a missing executable no longer dumps the whole
  PATH into the error (`No viable candidates found in PATH "…"`). Spawn
  failures now say `command not found in PATH`; other spawn errors keep
  only their first line.
- `src/ui.rs`: failed-session errors are collapsed to one line and
  truncated to the pane width, so they cannot wrap across the screen;
  the sidebar hint is split into two short lines that fit the 30-column
  sidebar instead of wrapping mid-word.
- `src/models.rs`: the status bar shows a short `failed` label instead of
  the full error message (the full message stays in the pane).
- Added `tests/ui_tests.rs` — 3 rendering regression tests using ratatui's
  `TestBackend` to render the app at a fixed size (spawn error is short,
  long error stays on one line, sidebar hints do not wrap).
- Tests: `cargo test` — 39 passing, 1 ignored (live opencode smoke).
- Reproduced with a missing-command provider: before the fix the error
  wrapped across 9 lines and overflowed the status bar; after it is one
  short line.
- Rebased onto main through Phase 15; sidebar hints now include the `ctrl+r`
  rename and `ctrl+p` model hints from those phases.

## Phase 17 — Rendering verification (test expectation sync)

**Done.**

- Verified with the real release binary driven in a project-local pty example
  (at 24x100 and 24x80): a missing-command provider renders one short error
  line in the main pane, the status bar shows `failed`, and the sidebar hints
  are three short lines — no wrapping or PATH dump.
- `tests/ui_tests.rs`: updated `sidebar_hint_does_not_wrap_mid_word` to expect
  the current three hints (`ctrl+r` rename, `ctrl+p` model, `tab next`), which
  were added by Phases 12 and 14 after the test was written. The stale two-line
  assertion was the only failing test on main.
- Tests: `cargo test` — 40 passing, 1 ignored (live opencode smoke).

## Phase 18 — Alternate screen (no stale shell content)

**Done.**

- `src/tui.rs`: enter crossterm's alternate screen on startup and clear it
  before the first draw; leave it and disable raw mode on exit. Shell output
  from before rally started is no longer visible behind the TUI (the user's
  screenshot showed old `cargo build`/`ls` lines bleeding through).
- `tests/alt_screen_tests.rs`: pty regression test — seeds a vt100 screen with
  a stale-content marker, launches the real binary, and asserts the marker is
  gone and the alternate screen is active.
- Tests: `cargo test` — 41 passing, 1 ignored (live opencode smoke).

## Phase 19 — Chats panel: auto-detect chats (local + SSH), switch between them

**Done.**

- New `src/chat_detect.rs` — discovers opencode chats on a machine:
  `opencode session list --format json` run locally, or over ssh
  (`ssh host "opencode session list --format json"`). Parses `{id, title,
  updated, created, directory}` into `DetectedChat` (unit-tested, incl. a
  real sample).
- `App::detect_chats()` — called on `new_at` (local machines) and when the
  new-session wizard finishes a "connect"; runs detection for every machine,
  adds rally sessions for any opencode chat not already present (idempotent,
  deduped by id), sorts sessions newest-first by `created_at`, and persists
  to `rally.json`.
- Discovered chats have `kind: SessionKind::Chat`, `provider_id: opencode`,
  `machine_id`, `cwd`, `created_at`; `Session::is_chat()` / `chat()` /
  `chat_mut()` exist, and `start_turn` resumes them with `opencode run -s
  <ses-id>`.
- Switch between chats: `tab`/`shift+tab` focus cycling (existing), Enter on a
  focused chat sends the composer as a turn.
- Tests: `cargo test` — 19 passing (14 unit + 4 app + 1 chat), 1 ignored.
- Live check: `opencode session list --format json` in `~/work/personal/rally`
  returned 2 chats (`ses_e07a78671ffeHPR88XMAatWdIu`, `ses_e11fc8611ffeEY777pMBgnW3qw`).

## Phase 20 — TUI design: pywal palette, sidebar groups, pane chrome

**Done.**

- `src/theme.rs` — reads `~/.cache/wal/colors` once and maps pywal ANSI slots
  to UI roles (accent, text, muted, green/red/yellow, panel). Falls back to
  ANSI/terminal colors when pywal is absent, so the TUI follows dwm/pywal
  instead of forcing a fixed palette.
- `src/ui.rs` — sidebar now has an accent " sessions " header, sessions grouped
  by machine (`▸ <machine>`), status icons colored by pywal semantics, a divider,
  and muted hints. Main pane has an accent border with a `name · provider` title;
  status bar uses panel background and semantic colors. Wizard, rename and model
  picker are centered modal panels with `Clear` and an accent border.
- `tests/ui_tests.rs` — updated to read content inside the new pane chrome;
  isolated the hint test from locally-detected chats so it stays deterministic.
- `src/lib.rs` — exports the new `theme` module.
- Tests: `cargo test` — 47 passing, 1 ignored (live opencode smoke).
- Verified by launching the release binary in a pty and printing the screen.

## Phase 21 — Server switcher (ctrl+s)

**Done.**

- `src/app.rs`: `active_machine: Option<String>` filter; `Mode::MachinePicker`
  with `ctrl+s`; picker lists "All servers" plus every machine, starts on the
  current one; Enter selects and focuses the first visible session, Esc
  cancels. `visible_indices()` and `focus_cycle()` now respect the filter so
  `tab` only cycles the selected server's sessions/chats.
- `src/ui.rs`: picker overlay with accent chrome; sidebar shows the active
  server and `ctrl+s all` hint; hints updated (`ctrl+p model · ctrl+s server`).
- `tests/machine_tests.rs`: 2 tests (picker opens and filters, tab cycles only
  visible and "All servers" restores). `tests/alt_screen_tests.rs` now waits
  for the alternate screen instead of a fixed sleep (removed flake).
- `tests/ui_tests.rs`: hint assertion updated for the new key.
- Tests: `cargo test` — 49 passing, 1 ignored (live opencode smoke).

## Phase 22 — Login screen: logo banner + environment checker + provider picker

**Done.**

- Copied the `0xSSfL` ASCII logo from the dwm dotfiles into the project at
  `assets/0xSSfL.txt` (no external path dependency).
- New `src/environment.rs` — checks every configured machine in parallel
  (3 s bound): local is always reachable; SSH hosts get a BatchMode `ssh true`
  test. For each reachable machine, detects which CLI providers are installed
  (`command -v` locally; remote `for c in …; do command -v "$c"; done`).
- `App::begin_login()` starts the flow; `Mode::Startup` renders the logo plus
  the environment list (with agent counts / offline), then a provider list.
  `enter` on an environment "connects" (sets `active_machine`) and shows its
  providers; `enter` on a provider sets `active_provider` and opens the chats.
- `visible_indices()` now filters by both environment and provider, so the
  sidebar shows the chats for the provider you selected.
- `tests/startup_tests.rs`: 3 tests (flow selects env → provider, provider
  filter, login screen renders logo). `src/environment.rs` has 3 unit tests.
- Tests: `cargo test` — 55 passing, 1 ignored.

## Phase 23 — Fix environment check (fast SSH, instant startup)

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

## Phase 24 — Rally Connect (relay, identity, E2E, headless tasks, TUI mirrors)

**Done.** Validated by the human.

- `src/connect/`: identity (GitHub via `gh api user`), crypto (X25519 + AES-GCM),
  self-hosted relay (HTTP, per-account device registry, encrypted frames),
  client (ureq), config (`~/.config/rally/connect.json`), headless `serve`,
  CLI (`rally connect setup|devices|launch|poll`, `rally serve`), and a
  background mirror poller.
- TUI: `ctrl+shift+c` opens the "Run on" device picker; type a prompt, `enter`
  launches the task on the chosen computer. The remote task appears in the
  sidebar as a mirror chat marked `↗`, with streamed output + done/failed.
- Full pipeline verified: two devices under one GitHub account, a task launched
  from the laptop ran on the server via `opencode run`, and the output (`PONG`)
  streamed back encrypted through the relay.
- Design: `docs/superpowers/specs/2026-11-20-rally-connect-design.md`.
- Tests: `cargo test` passing; `tests/relay_tests.rs` (register/devices/encrypted
  roundtrip) and `tests/pipeline_tests.rs` (full launch → remote run → stream).
- After the engine swap in Phase 25, this code is preserved under
  `old-rally/src/connect/` as a porting reference; it is not part of the new
  engine binary yet.

## Phase 25 — Login environments come from Connect devices

**Done.** Merged into `main` via PR #26.

- Login environment list uses **Connect relay devices** as the source of
  truth instead of SSH hosts: `rally connect setup` reports installed agent
  CLIs (`harnesses`), the relay tracks presence (`last_seen`, refreshed on
  poll), and devices seen in the last 15 s show as online with agent counts.
- SSH machines are only a fallback when Connect is not configured.
- Mirror chats are tagged with the target device so they stay visible when
  that environment is selected; chat reconciliation never prunes mirrors.
- Test: `tests/connect_env_tests.rs` (devices are the env source, presence
  tracks `serve`). Full suite passing.
- After the engine swap, this code is preserved under `old-rally/` as a
  porting reference; the new engine still seeds environments from
  `~/.ssh/config`.

## Phase 26 — Persistent left panel + prefix keys (feat/rally-ui)

Retrofitted the TUI with a persistent left panel and leader-key navigation.
This replaces the old floating/right sidebar overlay.

- **Environment model** — `crates/rally-tui/src/context/environment.rs`:
  local machine + machines parsed from `~/.ssh/config` (wildcards skipped),
  exposed on `AppContext` with `active_machine()` / `set_active_machine()`.
- **Sidebar sections** — Environments + Sessions (active rows marked) added
  above the existing Session/Context/MCP/LSP/Diff sections in `sidebar.rs`.
- **Left layout** — `panel_layout()` splits the terminal into a fixed 42-col
  left panel + main pane; used by both `SessionView` and `HomeView`, so the
  panel is visible from launch (the earlier build only had it in sessions).
- **Click routing** — clicking an environment switches it; clicking a session
  opens it (`app.rs` matches on `SidebarRow`).
- **Prefix keys** — `ctrl+b` added as a second leader trigger (alongside the
  existing `ctrl+x`); `?` opens help. Reused the existing leader system rather
  than adding duplicate state.
- **Docs** — README "Left panel & prefix keys"; design + plan in
  `docs/superpowers/`.
- Files changed: `context/environment.rs` (new), `context/mod.rs`,
  `context/app_context.rs`, `components/sidebar.rs`, `components/session.rs`,
  `components/home.rs`, `components/mod.rs`, `app/app.rs`, `README.md`.
- Tests: `cargo test --workspace` — all pass except a pre-existing parallel
  env-var race in prompt tests (single-threaded: 16/16 pass). New tests:
  environment parsing, sidebar sections, panel layout/click routing, home
  panel, prefix helpers.
- Release build clean (`cargo build --release`); startup ~8 ms.
- Validated by the human, then committed and pushed as PR #25.

## Phase 27 — Current environment in panel + switch command (feat/rally-ui)

- **Current env only** — the left panel no longer lists every machine. The
  `Environment` section at the top shows a single row: the machine Rally was
  entered with. Inactive machines are not rendered.
- **Switch command** — `/env` (aliases `/environment`, `/machine`) and the
  `ctrl+b` → `e` leader key open a new `EnvironmentSelectDialog`. Up/Down move,
  Enter applies via `AppContext::set_active_machine`, Esc cancels. Pickers are
  built from the same `EnvironmentContext` machines as before, so no new config
  source was introduced.
- Files changed: `components/sidebar.rs`, `components/dialogs/environment_select.rs`
  (new), `components/dialogs/mod.rs`, `components/mod.rs`, `command.rs`,
  `app/app.rs`, `README.md`, plus tests.
- Tests: new `sidebar_shows_only_current_environment`, `environment_switch_tests`
  (3 tests) — all pass. Full suite passes except the pre-existing timing-flaky
  prompt autocomplete test `tab_autocomplete_uses_first_candidate`, which also
  poisons the test mutex and cascades into two more failures.
- Build: release build verified by the human; committed and pushed as PR #25.

## Phase 28 — Rally Connect ported onto the opencode engine (feat/ocd-replace)

**Done (local, awaiting validation).**

The engine swap replaced rally's own TUI/server with the opencode v2 Rust port
(now `rally-*` crates). Phase 25's login-environment feature lived in the old
engine and was lost in the swap; this phase ports it onto the new one.

- New crate `crates/rally-connect/` — the whole Connect stack, rebranded and
  async (reqwest/tokio/axum instead of ureq/hand-rolled HTTP):
  - `protocol.rs` — `Device` (with `harnesses`, `last_seen`), `Frame`,
    `TaskFrame` (`task.start`/`task.chunk`/`task.done`), `ONLINE_WINDOW_MS`.
  - `crypto.rs` — X25519 + AES-256-GCM sealed frames (nonce-prefixed,
    base64), secret never printed by `Debug`, key round-trips through base64.
  - `client.rs` — `/v1/register`, `/v1/devices`, `/v1/frame`, `/v1/frames`.
  - `relay.rs` — the self-hosted relay on axum; registration replaces the same
    device id, and every `/v1/frames` poll refreshes `last_seen` (presence is
    the poll, no separate heartbeat endpoint).
  - `config.rs` — `connect.json` in the app config dir, `0600` on Unix.
  - `identity.rs` — GitHub account from `gh api user` (`gh:<id>`), so every
    machine signing in with the same account lands in one device group.
  - `environment.rs` — **PR #26's feature**: relay devices are the login
    environment list, online = seen within 15 s, online first then by name,
    `summary()` renders `laptop · 2 agents` / `· offline`.
  - `machines.rs` — `machines.json` says *how to reach* a device (`url` +
    `password`, or an `ssh` host); the relay deliberately carries no address.
  - `presence.rs` — the `serve` loop: presence heartbeat *and* the place
    incoming transfers are accepted.
  - `sync.rs` — **sharing a project through the relay** (no SSH): walks the
    directory (honouring `.gitignore`, skipping build output), then streams
    `sync.begin` → `sync.chunk` (explicit offsets) → `sync.end` frames, each
    sealed to the recipient's X25519 key so the relay still sees only
    ciphertext. The transfer is one-way on purpose: both ends poll the same
    per-device queue, so a sender waiting for an `accept` reply would have it
    drained by its own `rally serve` and hang.
  - `receive.rs` — the accepting half: `Begin` maps a transfer id to a folder
    under the share root, chunks are written at their offsets as
    `<name>.rally-part` and renamed when whole (an interrupted transfer never
    replaces a good file), and `safe_join` refuses `..`/absolute paths while a
    project name is reduced to its leaf, so a peer cannot write outside the
    share root. `End` drops the transfer and logs where it landed.
- CLI: `rally connect setup|devices|share|launch|poll` and `rally relay`
  (`crates/rally/src/commands/connect.rs`, wired in `cli/spec.rs` +
  `commands/mod.rs`). `setup` reports the installed agent CLIs as `harnesses`;
  `share` pushes a project to another device through the relay and reports
  where it landed.
- **Multiple account groups** (`identity.rs`, `config.rs`, `multi.rs`): the
  account key defaults to `gh api user`, which splits machines signed in to
  different GitHub accounts (a server as `SouhaibKarbous`, a laptop as
  `0xSSfL`) into groups that never see each other. `--account KEY`
  (repeatable) or `RALLY_CONNECT_ACCOUNT=a,b` joins a machine to explicit
  shared keys instead; `connect.json` keeps a primary registration plus
  `extra`, old single-account files still load, and `multi::*` fans device
  listing/polling/heartbeat over every group and merges the results (a device
  in two groups stays one row, newest `last_seen` wins).
- `rally serve` polls the relay every 5 s (`serve.rs`), so a machine running
  the server shows as online on the login screen and goes offline when it
  stops.
- **Login screen** (`crates/rally/src/login.rs`): on a bare `rally`, when
  Connect is configured or `machines.json` is non-empty, a picker lists
  `Local` first and then every relay device (name + agent count +
  online/offline), plus configured machines the relay has not seen. Picking a
  `url` machine connects straight to its `rally serve`; picking an `ssh`
  machine runs `ssh -L` with `rally serve` on the far end, so the tunnel and
  the remote server live and die together. `--server`, `--standalone` and a
  non-TTY skip the picker, as does having nothing configured.
- Rebrand finished for the engine: every crate is `rally-*` (directories,
  package names, `rally_*` identifiers), plus the remaining user-visible
  strings (`OpenCode` in help/uninstall/ACP/remote warnings, `ocd` in the
  wizard banner and golden fixtures).
- Files changed: new `crates/rally-connect/` (8 modules),
  `crates/rally/src/commands/connect.rs`, `crates/rally/src/login.rs`,
  `crates/rally/src/serve.rs`, `crates/rally/src/cli/spec.rs`,
  `crates/rally/src/commands/mod.rs`, `crates/rally/src/main.rs`,
  `crates/rally/Cargo.toml`, `crates/rally/tests/connect.rs`,
  all crate manifests/dirs renamed, golden fixtures, `PHASES.md`, `README.md`.
- Tests: `crates/rally-connect` unit tests (crypto round-trip, third-party
  rejection, config permissions + multi-account round-trip + old-file
  compatibility, environment presence/sorting/summary, machine lookup, account
  key parsing, path-traversal refusal on both ends, chunked transfer with
  explicit offsets, `.gitignore`/build-output filtering, `.rally-part`
  cleanup, project folder reuse), `crates/rally/tests/connect.rs`
  end-to-end against a real `rally relay` (setup registers, peers are listed,
  config is `0600`, harnesses reported, `serve` flips a device online, another
  account is invisible, one machine joining two accounts sees both machines,
  comma separated keys, **a project travelling through the relay with no SSH**
  and landing byte-identical with build output excluded, missing config error,
  `/health`), and `crates/rally/src/login.rs` unit tests. The relay is started
  with `--port 0` and prints the port it bound, so parallel tests never race
  for a port. `cargo test --workspace --no-fail-fast`: green.
- Fixes found while getting the whole suite green:
  - Test expectations that still named the old data dirs
    (`state/opencode`, `config/opencode`, `data/opencode` in `e2e.rs`,
    `heap_dump.rs`, `remote.rs`, `upgrade.rs`) now use `rally`. The
    `opencode.db` filename, `opencode.json`, `OPENCODE_*` and the
    `opencode` Basic-auth user are upstream-compatible and stay.
  - The shipped completion scripts (`crates/rally/assets/completions/*`) still
    said `ocd`/`OpenCode` and lacked `connect`/`relay`; they are rebranded and
    the golden captures refreshed.
  - The version line keeps `(opencode X.Y.Z)`: that names the upstream API
    version rally is compatible with, not our branding.
  - `crates/rally/tests/common/mod.rs` pins `SHELL` to a system shell. Tests
    point `HOME` at a temp dir, so a `SHELL` that resolves its binary relative
    to `HOME` (a wrapper like `~/.local/bin/zsh`) made every background-shell
    test fail with exit 127 — `run`'s "wait for background jobs" path and the
    ACP "a shell wakes a turn" test both depended on it.
  - `upgrade` tests copy the ~340 MB binary per case; on a small `/tmp` tmpfs
    they hit `EDQUOT`. Run the suite with `TMPDIR` on a real filesystem, and
    **outside `$HOME`**: config discovery walks up to the filesystem root, so a
    temp dir under `$HOME` makes the real `~/.opencode` a discovered ancestor
    and fails the tests that assert on the discovered directories.
  - The mini splash still said `▪ oc mini` (upstream's "opencode mini" short
    form). It is user-facing, so it is `▪ rally mini` now, mono `[O] rally
    mini`; the recorded footer frame and the layout widths moved with it.
    `Continue rally mini -s <id>` already had the right name.
  - **rally could not start while opencode was running.** The port was
    inherited verbatim from upstream: `0xC0DE` (49374) for release channels and
    `0xC0DF` (49375) for `local`. A running opencode service holds `0xC0DE`, so
    every `rally` start died with "Managed service port 49374 ... already in
    use". `channel_port` now hashes `"rally-" + channel` into rally's own
    namespace (`latest` 18107, `local` 48164), so the two tools never contend;
    the Windows `0x7000` remap still applies. `default_registration_path` also
    still wrote `~/.local/state/opencode/` (dead code, but wrong); it is
    `~/.local/state/rally/` now. Tests: a new
    `rally_does_not_take_opencodes_service_ports`, and the `free_port` guards in
    `remote.rs`/`upgrade.rs` exclude rally's ports instead of opencode's.
  - Docs contradicted the data-isolation rule in four places and now say it
    plainly: `docs/STATE.md` gave the DB as `~/.local/share/opencode/opencode.db`
    (rally's is `.../rally/opencode.db`), and `docs/UPGRADE-2.1.4.md` claimed
    "rally and opencode share the same files" in its heading, its risk row and
    its rename-collision note. It is the same *format* in rally's own
    directory, never the same file.
  - `context.md` still described the pre-swap ratatui app; it is rewritten as
    the architecture record (own data, the provider families and integrations,
    model switching, cross-provider subagents, Connect, and the known gaps), and
    `AGENTS.md` now carries the data-ownership and product-shape rules.
  - The Plan agent's scratch directory was `~/.opencode/plan` — upstream's path,
    carried over verbatim by the port. rally owns its data, so `plan_dir()` is
    now `<data>/rally/plan` (`~/.local/share/rally/plan`) and the `edit` allow
    rule, the Plan-mode reminder text and `PlanHooks` all follow it.
    `Agents::builtin()` / `plan_enter()` no longer take `home`; they resolve
    rally's own data dir, so no caller can reintroduce the old path.
  - `rally uninstall` did not know about `scripts/install.sh`, which installs to
    `~/.local/bin/rally` and adds a `# rally` PATH block. Detection now
    recognises that layout (`method: script`) and treats it like the curl
    install: it offers the binary's removal path and cleans the shell configs.
    `clean_shell_config` strips the `# rally` block, and only that block —
    `~/.local/bin` is also a directory users add for their own tools, so a bare
    PATH line is left alone.
- Pre-existing environmental failures in `rally-codemode` (not caused by the
  rebrand; they are upstream's recorded expectations against this machine's
  glibc and tzdata):
  - `stdlib_number` (`math`, `sampled_formatting_and_math`) and one case per
    `upstream_replay` suite differ by 1–2 ULP in `acosh`/`cos`/`sin`/`tanh`/
    `hypot`/`pow`/`atan2`. The values were recorded with Bun on an older
    glibc; this machine has glibc 2.43, and `gcc` and Python's `math.acosh`
    both print this machine's digits, not the recorded ones. Every differing
    function is in the test's own `LIBM` list, whose gate only skips
    *non*-`x86_64-linux-gnu` targets.
  - One `Date` case (`parity.test.ts:321`) fails because `/etc/localtime` is
    `Africa/Casablanca`, whose tzdata gives a negative offset (-60) at that
    instant, so the test's `Date.UTC(...) - offset*60000` identity cannot
    hold. Node fails it identically; with `TZ=UTC` it passes.
  - One `suspend` replay case ("a suspend from another fiber…") times out on
    this machine's load; it does not reproduce on an idle machine.
- **Reading another machine's chats (no SSH, no `machines.json`)** — added to
  this phase:
  - Relay: `Frame` gained `#[serde(default)] id`, assigned on `POST /v1/frame`;
    `GET /v1/frames?peek=1` returns pending frames without removing them (the
    plain poll still drains exactly as before); new `POST /v1/ack` removes only
    the listed ids, checks that the token owns the device, treats unknown ids
    as no-ops, and both paths refresh `last_seen`. `client.rs` gained
    `poll_frames_peek` / `ack_frames`.
  - `crates/rally-connect/src/chat.rs`:
    `ChatFrame::{Request,Response}` / `ChatOp::{List,Read}` tagged frames with
    the correlation id **inside the ciphertext**; `request()` resolves the
    target through `multi::devices_by_account`, seals to its public key, peeks
    our own device every 300 ms, verifies the sender's key from the relay's device
    list (never `frame.from` alone), acks only the consumed reply, and times out
    with an "online + running `rally serve`" hint.
  - Responder: `chat::answer` uses `rally_backend::store::list_sessions` for
    `chat.list` and `store::messages` (200 most recent, existence checked via
    `session_get`) for `chat.read`; malformed/unknown input becomes `ok:false`
    with an error string, never a panic. `chat::respond` seals the reply back to
    the requester's key looked up in the device list. `rally serve` now spawns
    the heartbeat **after** `runtime::build` in both `run_plain` and
    `run_service`, passing `rt.app.db`; the loop peeks, answers requests,
    accepts sync transfers, acks responses/unknown frames, and still works with
    no Connect config.
  - CLI: `rally connect chat <target> [--session <id>] [--limit <n>] [--json]
    [--timeout <secs>]`, with a session table, a truncated message transcript,
    raw JSON output, and a warning when a local managed service could consume
    the reply. `docs/USAGE.md` gained "Reading another machine's chats"
    (setup, the `gh:81821313` / `gh:312888897` two-account note, target must be
    online and serving, nothing over SSH).
  - Files changed: `crates/rally-connect/{Cargo.toml,src/{protocol,client,relay,
    chat (new),presence,sync,lib}.rs}`, `crates/rally/src/{serve.rs,
    cli/spec.rs,commands/{connect,mod}.rs}`, `docs/USAGE.md`, `PHASES.md`.
  - Tests: `cargo test -p rally-connect` — 53 passed (relay peek/ack/drain +
    ownership, frame timestamps, chat frame tags, unknown session error,
    encrypted request/response against an in-process relay, and the response
    grace window). `cargo test -p rally --no-fail-fast` with
    `TMPDIR=/var/tmp/rally-tmp` — all integration suites pass (`connect` 9/9,
    golden decode, etc.); the binary's wizard snapshot and the golden root-help
    captures fail only because another agent added an unrelated top-level
    `usage` command to `cli/spec.rs` in the same worktree while this was being
    tested, shifting the expected help/snapshot lines. Neither failure touches
    the nested `connect chat` command. `cargo check -p rally` — clean.
  - **Multi-account per provider** — one provider can hold many accounts, each
    labelled and switchable:
    - `rally auth login <integration> --label <name>` adds a **new row** every
      time instead of overwriting; `rally-ai`'s
      `Integrations::create_credential` rejects a label already used by the same
      integration (case-insensitive) with a message naming the conflict, and
      still generates `name`, `name 2`, … when no label is given. Covers key,
      external, OAuth and command logins.
    - `rally auth list` prints every connection with its integration, label,
      credential id, `stored`/`environment` type and an `(active)` marker on the
      selected row (`list_rows`, a pure function, so the renderer is testable).
    - `rally auth switch` / `auth logout` accept a **label or an id** (label
      preferred, ambiguous labels list the ids); the picker shows labels with the
      id only as a hint. Selection is per integration — the store's
      `active` row — which is what `Models::credential()` resolves through.
    - Not per session: `session_v2` / `session_message` / `SessionInfo` carry no
      credential field, so pinning an account to one session would need a schema
      migration; deliberately left out.
    - Files: `crates/rally/src/{cli/spec.rs,commands/auth.rs}`,
      `crates/rally-ai/src/credentials/integration.rs`,
      `crates/rally-ai/tests/{credentials_store,credentials_integration}.rs`,
      `crates/rally/tests/golden/{cli,parse}.json`, `crates/rally/README.md`,
      `docs/USAGE.md`.
    - Tests: `cargo test -p rally-ai` green (incl.
      `many_accounts_switch_and_logout_promotes_sibling`,
      `explicit_labels_are_unique_but_logins_add_rows`); `cargo test -p rally`
      116 unit tests green incl. three new auth tests, golden fixtures updated.
  - **Provider router (failover)** — opt-in, off by default, in `cli.json`:
    ```json
    "router": {
      "enabled": true,
      "chain": ["100milionseek/personal", "opencode/glm-5.3-flash-free"],
      "on": ["rate_limit", "quota", "auth", "overloaded"]
    }
    ```
    Entries are `provider/model` or `provider/label/model`. `crates/rally-core/
    src/router.rs` classifies a failure into `rate_limit` (429, `402
    insufficient_quota`, `provider.quota`), `auth`, `overloaded`, `unreachable`,
    `timeout` or `other`, and the runner intercepts **both** failure paths: the
    retryable `Outcome::Retry` and the non-retryable `StepError::Failed` (bad
    key, exhausted quota, overload — the case this exists for). A switch re-runs
    the step on the next chain entry **in the same turn**, keeping session id,
    committed history, agent, tool registry and cancellation; only the resolved
    model changes, via a context-load override that never persists to the
    session, and the retry budget resets so the fallback is not inheriting the
    broken provider's backoff. The user's own model is tried first, every entry
    runs at most once per turn (so a broken chain cannot loop), and exhaustion
    fails with the original error plus a note that the chain was tried. `other`
    errors never switch — a 400 or a tool error hopping providers would hide the
    bug. The switch is visible: `router::notice` commits a `SessionEvent::
    Synthetic` that projects into the transcript as "Provider router switched
    from A to B because `rate_limit`". Files: `crates/rally-core/src/{router.rs
    (new),lib.rs,runner.rs}`, `crates/rally-config/src/cli/schema.rs` (+ the
    `router` key, or the decoder strips it), `crates/rally-config/tests/cli.rs`,
    `crates/rally-tui/src/config.rs`. Tests: `cargo test -p rally-core` green
    (203 lib tests incl. 9 `router::tests`); `cargo test -p rally-config` green
    incl. a decode/comment-preserving round trip. Known limit: no runner-level
    test with a stubbed failing transport, and a mid-turn steer that changes the
    model is ignored while the router holds a fallback.
  - **Two bugs found while reviewing the agents' work** (both would have been
    silent):
    - *The heartbeat could steal a chat reply.* Both `rally connect chat` and
      `rally serve`'s heartbeat peek the same relay queue, and the heartbeat
      acked every `chat.response` it saw — including the one the requester was
      still waiting for. The requester polls every 300 ms, the heartbeat every
      5 s, so a reply could be removed by the heartbeat before the requester
      read it: a chat that timed out for no visible reason, roughly 1 run in 20.
      `Frame` gained a relay-assigned `time` (stamped in `POST /v1/frame`, never
      trusted from the sender, `0` from older relays) and the heartbeat now
      leaves a response younger than `RESPONSE_GRACE_MS` (5 s) alone, acking
      only frames old enough that no requester can still be waiting
      (`response_is_orphan`, 4 tests). `chat::POLL_INTERVAL` is shared so the
      window is sized against the real poll cadence.
    - *A labelled chain entry could switch the wrong provider's account.*
      `router::activate_credential` matched the label alone, but labels are
      unique **per integration**, not globally — so `100milionseek/personal`
      could activate `openai`'s `personal` row if it happened to be the first
      match. It now takes the `provider_id` and matches on both. The regression
      test fails on the old code and passes on the new.
    - Tests: `cargo test -p rally-connect` 53 passed; `cargo test -p rally-core
      --lib router::` 9 passed.
  - **A breakdown row for a provider with no quota was a dead end.** `enter` on
    a model row opened the per-model limits view, which for anything but
    OpenCode Console said "No limits apply to X" — and since almost every model
    the user actually runs is on such a provider, the primary interaction of the
    dashboard showed nothing. The detail now leads with the recorded usage for
    the selected range (tokens, sessions, input/output/cache, account, cost,
    "unpriced" rather than `$0.00`) and only then appends the limits when a
    provider really reports them, ending with "No remaining allowance reported
    by this provider." The range is read from the dashboard underneath, not
    defaulted to 30 days. Regression test
    `a_breakdown_row_for_a_provider_without_limits_still_shows_its_recorded_usage`
    fails without the fix.
  - **`~/.config/rally/providers.json` and `rally.json` are dead files.** They
    are the old engine's config (a sample `providers` list and a `sessions`
    array); nothing in the new tree reads either name — grep for the literals
    finds no reader. The new engine's config is `cli.json`, `opencode.json`,
    `connect.json` and `service.json`. Leaving them behind is harmless but
    misleading (they look like they configure providers when they do not);
    removing them is the user's call.
  - **Provider-wide usage** (`/usage` + `rally usage`): `/usage` is now a big
    analytics dashboard over every connected provider, not an OpenCode Console
    page. It has a total figure and provider legend, a daily processed-tokens
    area chart (one bucket per local day, empty days included), a totals strip
    with cache savings from the per-model cost entries (`—` when unpriced), a
    stacked token-type bar, and a selectable `Model` / `Day` breakdown whose
    rows open the existing per-model limits detail. The header toggles
    `Past 24h / 7 / 30 / 90 days` and `Cost / Tokens / Limits`; `1`–`4`, `tab`,
    `d`, `↑↓`, `enter`, `ctrl+r` and `esc` drive it. The `Limits` view lists each
    integration with a saved credential (labels from `credential.list`),
    locally recorded sessions/tokens/cost and a live `limit` only where a
    provider really reports one. `usage.show`, `PURPOSE` / `MODEL_PURPOSE` /
    `MODEL_LIMIT_PURPOSE`, the prompt label, sidebar block and low-limit
    warnings still work. `crates/rally-core/src/provider_usage.rs` is the single
    aggregation (provider → model → credential label) shared by the CLI and
    TUI, with a `QuotaSource` extension point implemented only for OpenCode
    Console via the existing `usage_limits::get` — no quota endpoints invented,
    and a failed refresh becomes "unknown". The new `rally usage [--json]
    [--since DAYS] [--provider ID]` reads rally's own SQLite directly, so
    recorded usage works offline; rate-limit headers parsed by `rally-ai` are
    only attached to failed responses and are not persisted, so they are not
    surfaced. Files: `crates/rally-core/src/{provider_usage.rs (new),lib.rs}`,
    `crates/rally/src/{cli/spec.rs,commands/{usage.rs (new),mod.rs},tests/golden/wizard.json}`,
    `crates/rally-tui/{Cargo.toml,src/{api/mod.rs,store/mod.rs,ui/{chart.rs
    (new),usage_view.rs (new),dialog.rs,mod.rs},app/{mod,usage,input,
    usage_tests}.rs}}`, `docs/USAGE.md`, `PHASES.md`.
- NOT committed/pushed — pending human validation.

## Phase 29 — Import chats from other coding apps (feat/ocd-replace)

**Done (local, awaiting validation).**

History follows the user into rally: an in-TUI picker and a CLI subcommand
import the chat history of another coding app into rally's own database. This
is the roadmap's "import other CLIs' chats" item, built on the rule that rally
never shares another tool's storage — every read is explicit, read-only and
user-initiated, and the destination is always rally's own `opencode.db`.

- **`crates/rally-core/src/import.rs` (new, ~1000 lines with tests)** — the one
  implementation both front ends call:
  - `detect_sources()` / `detect_sources_in(home)` → `Vec<SourceInfo>`. Every
    known source is listed, present or not, with `sessions`, `messages`,
    `available` and the `reason` it cannot be imported ("not installed (no
    database)", "no sessions found", "no transcripts found", a read error).
  - `import(source, dest) -> Result<ImportOutcome>` — refuses
    `source == dest`, a missing source is a clean `anyhow` error, never a panic.
  - `picker_rows(&[SourceInfo])` → `PickerRow { value, title, detail, disabled }`
    for the TUI, so the picker and the CLI show the same text.
  - `ImportOutcome::summary(source)` → the one honest line ("Imported 58
    sessions and 14,267 messages from opencode", "… (58 sessions and 14,267
    messages already present)", "…, 4,178 entries with no rally equivalent
    skipped"), with a thousands separator and correct plurals.
- **opencode** (`~/.local/share/opencode/opencode.db`) — a structural SQLite
  copy, because its schema *is* rally's: `ATTACH 'file:…?mode=ro' AS src` and
  `INSERT OR IGNORE … SELECT` over `project` → `blob` → `workspace` →
  `session_v2` → `session_message` → `session_part` → `blob_ref` →
  `event_sequence` (foreign-key order). Column lists are intersected between
  `main` and `src`, so an older source cannot fail the whole import. `event`
  rows are not copied — the projected `session_message` rows are what rally
  reads — and are counted as `skipped_events`. `credential`, `account*` and
  `control_account` are never touched: secret material stays where it is.
- **codex** (`~/.codex/sessions/**/*.jsonl`) — a JSONL parser over
  `response_item` / `payload.type == "message"` only: `user` →
  `Message::User`, `assistant` → `Message::Assistant` with one
  `AssistantContent::Text` and `FinishReason::Stop`. Reasoning,
  `function_call`, `function_call_output`, `custom_tool_call`,
  `agent_message` and `additional_tools` are counted as skipped; structural
  lines are not. Harness scaffolding (`<environment_context>`,
  `<external_codex_apps_open_page>`, and the `# AGENTS.md instructions for
  <dir>` block codex injects as a user message) is skipped as non-chat, and the
  first real user message becomes the title (80 chars, `…`). Session ids are
  `ses_` + a dashless UUID, message ids `msg_` + 24 hex of
  SHA-1(`codex:{session}:{index}`), and `version` stores `"codex"`.
- **claude** (`~/.claude/projects`) — detected and reported as "nothing to
  import"; no speculative parser was written for a format we have not read
  end to end.
- **The source is never modified.** It is opened read-only and a test keeps a
  live writer with `wal_autocheckpoint = 0` and asserts the `.db` bytes, the
  rows *and* the committed-but-uncheckpointed `-wal` contents are unchanged
  while the WAL-only session still imports. (SQLite creates empty `-wal`/`-shm`
  sidecars next to any WAL database it opens, even `mode=ro`; that is library
  bookkeeping, verified with a separate repro.) The destination is opened
  through `Database::open`, so a stray `auth.json` beside it can never be
  pulled in.
- **The import is idempotent**: `INSERT OR IGNORE` plus a
  `session_id IN (SELECT id FROM main.session_v2)` filter, so a second run
  reports "0 imported, all of it already present" instead of duplicating or
  pretending. Rows already in the destination are counted as skipped, never
  hidden.
- **TUI — `crates/rally-tui/src/app/import.rs` (new)** — `session.import`
  (slash `/import-app`, group `Session`) opens a keyboard-only picker over
  `ui::dialog::{Dialog, Select, Opt, Action}`. Detection runs off the render
  path via `self.spawn`; `enter` imports, `esc` cancels, `ctrl+r` re-detects.
  The import itself runs in `tokio::task::spawn_blocking` (a full opencode copy
  moves ~15k rows), the result arrives as a toast — success with the counts, a
  warning for "nothing to import", an error toast for a failure, never a panic
  — and the session list and project names are re-fetched so the new chats
  appear without a restart. An unavailable source stays listed with its reason
  and `enter` on it explains itself instead of starting a doomed import; with
  `--server` the picker refuses, because the chats would land on a database the
  list never reads. (`Opt::disabled` is deliberately not used for the
  unavailable rows: the dialog's `filtered()` skips disabled options, so such a
  row would vanish instead of explaining itself — the reason lives in the
  dialog's data and is checked on `enter`.) The import writes through its own
  connection, so the server emits no events for those rows: the newest sessions
  are re-fetched explicitly, which is what makes the new chats appear in tabs
  and the palette and not only in an open session dialog.
- **CLI — `rally session import-app [source]`** (`crates/rally/src/cli/spec.rs`,
  `crates/rally/src/commands/session.rs`). With no source it lists the detected
  apps with counts or reasons; with one it imports and prints
  `outcome.summary()`. The existing `rally session import <file|url>` (JSON
  posted to the server) is untouched. `claude` is accepted and answers
  "nothing to import" rather than "unknown source", and the help, the
  completion scripts and the picker all name the same three apps.
- **Files**: `crates/rally-core/src/{import.rs (new),lib.rs}`,
  `crates/rally-tui/src/app/{import.rs (new),import_tests.rs (new),mod.rs,
  commands.rs,input.rs}`, `crates/rally/src/{cli/spec.rs,
  commands/{session.rs,mod.rs}}`, `crates/rally/assets/completions/{bash,zsh,
  fish,powershell}`, `crates/rally/tests/golden/cli.json`, `PHASES.md`.
- **Tests**:
  - `cargo test -p rally-core --lib import` → **16 passed** (201 filtered).
    Covers: sessions/messages import and idempotency, credentials never copied,
    the source database and its WAL never modified, importing into itself
    refused, a missing source is a clean error, absent sources listed with a
    reason, picker rows with counts/disabled, the codex transcript
    (title/directory/messages), the summary text.
  - `cargo test -p rally-tui --lib` → **518 passed, 0 failed, 5 ignored**,
    including the 5 new `app::import_tests` (unavailable sources stay listed
    with their reason, `enter` on one explains and keeps the picker, a remote
    server refuses, the picker opens on a loading row, and detection's rows
    cover every source with a reason when nothing is installed).
  - `cargo test -p rally --test golden` → **2 passed** (`session --help`,
    `session`, `session --server` and all six `--completions` cases updated for
    the new subcommand).
  - Verified end to end against a sandboxed `HOME`, with the release binary:
    73 sessions / 16,274 messages imported from the real opencode database and
    every one of those rows byte-identical in the destination (a sample
    session's 43 rows compared row by row, all 73 session ids present, 0
    missing); a second run importing 0 and reporting all of them already
    present; 30 codex sessions / 355 messages with 4,209 entries skipped
    (including the injected `# AGENTS.md instructions` blocks, which at first
    leaked in as 31 fake user messages and titles); `claude` reported as
    nothing to import; an unknown source rejected with the known list; and the
    destination left with 0 rows in `credential`/`account*`.
- **Keybind**: the picker is reachable as `/import-app` and from the palette;
  `("session.import", "none", "Import chats from another app")` is registered in
  `crates/rally-tui/src/keymap/defs.rs` next to `provider.connect`, so it lists
  in the keymap with no default chord (users can bind one).
- NOT committed/pushed — pending human validation.

## Phase 30 — Next (planned, not started)

The engine is now rally's own agent (see `context.md` for the architecture).
Pick the next item when you continue — in priority order:

1. **Agent-CLI presence check + startup notice.** rally already resolves
   `opencode` / `codex` / `claude` / `rally` with `which`
   (`crates/rally/src/commands/connect.rs`, `local_harnesses`) to advertise them
   to the relay, but it never tells the *user* one is missing. Add a startup
   check that surfaces a notice naming the missing CLI and the install hint —
   the server case matters most, where a silent absence looks like a broken
   agent. Should not nag: remember a dismissal per machine and CLI.
2. **A Claude Code transcript importer.** Phase 29 detects `~/.claude/projects`
   and reports "nothing to import" without a parser; `crates/rally-core/src/
   claude_agent/` already reads those files for display, so the mapping to
   `session_v2`/`session_message` is the next piece. Also add the TUI's
   keybind for `session.import` to `keymap/defs.rs`.
3. **Opt-in import of opencode's provider config.** rally does not read
   `~/.config/opencode/opencode.json`, so providers and keys declared there must
   be re-added through `/connect`. Add an explicit, user-initiated one-time read
   of that file to seed providers — reading config only, never its data dir,
   never writing back.
4. **Teams/architect** — spawn several agents (mixed machines, mixed providers)
   from a team definition to work in parallel on one project. Cross-provider
   subagents already work per call (`subagent.rs`); this is the multi-agent
   orchestration on top.
5. **Status refresh polish** — heartbeat/`Disconnected` handling for relay
   devices in the login picker and panel.
6. **Docs polish** — README improvements.

---
### How we validated (Phase 28)

- `cargo test --workspace --no-fail-fast` with
  `TMPDIR=/var/tmp/rally-tmp` (outside `$HOME` — see the note above) and
  `CARGO_TARGET_DIR` off the tmpfs.
- Remaining failures are environmental only, listed above: `rally-codemode`
  libm last-digit and tzdata cases.
- `cargo check -p rally --all-targets` clean.

## Phase 31 — Docs: a clean view of rally (ENVIRONMENTS, KEYMAP, Running rally)

- `docs/ENVIRONMENTS.md` (new): the machine-centric model — what a machine is
  (`rally connect setup`; `connect.json` 0600: relay, account key, device
  id/name/keypair/harnesses, token, extra), the relay
  (`rally relay --hostname 0.0.0.0 --port 7788`), the account-group model
  (default `gh:<id>`; the shared `--account` key on every machine — laptop
  and server example; `RALLY_CONNECT_ACCOUNT` alternative), the `rally serve`
  heartbeat (5 s poll, `ONLINE_WINDOW_MS = 15_000`; restart `rally serve`
  after setup), the fleet rail (`ctrl+x e`: machine headers, chat status
  dots, `+ New session`, `enter` opens the selected machine's environment;
  `ctrl+x shift+e` refresh), `rally connect devices` (`*` = this machine),
  known issues (harnesses report `none` without `~/.local/bin` in PATH;
  re-setup mints new devices; scp truncates the ~82 MB binary),
  troubleshooting table. Linked from README and USAGE.md.
- `docs/KEYMAP.md` (new): the `ctrl+x` leader keymap — every leader binding
  grouped by purpose, `alt+up`/`alt+down` message nav, `ctrl+x /` copy
  mode; `ctrl+x ?` remains the live source of truth.
- `README.md`: dropped the login/environment picker mentions (the picker is
  gone); added the "Fleets & machines" section + doc-table rows for
  ENVIRONMENTS and KEYMAP.
- `docs/USAGE.md`: dropped the login-picker sentence in "Your other
  machines"; the `/usage` dashboard is documented there already.
- `docs/BUILDING.md`: appended the "Running rally" section
  (`cargo test -p rally-tui --lib`, `cargo build --release -p rally`).
- No code changed; no cargo test run (docs only).

## Phase 32 — Fleet rail is an environment switcher (feat/ocd-replace)

**Done.** `enter` in the fleet rail (`ctrl+x e`) switches the TUI to the
selected machine's environment instead of opening the read-only summary:

- `crates/rally-tui/src/app/fleet.rs`: new `App::fleet_switch()` — the rail's
  `enter` handler: remote chat → `App::apply_switch()`; local chat →
  `fleet_open()` (unchanged session route); machine header → switch too
  (works with zero chats beneath it). `App::apply_switch()` moves the client
  and the stored options (`opts.url`/`opts.password`) to the endpoint via
  `Client::set_endpoint` — the swappable `Conn`, so the SSE stream follows;
  it also returns to Home and drops dialogs. When the machine cannot be
  switched to from here (no hook, `Ok(None)`), the chat's summary dialog is
  shown as before; a hook error toasts.
- `crates/rally-tui/src/app/fleet.rs`: new `SwitchHook` type — same
  injection pattern as `FleetSource`: the TUI cannot link `rally-connect`
  (relay transport), so the endpoint is resolved by the binary that can.
- `crates/rally-tui/src/app/mod.rs`, `crates/rally-tui/src/lib.rs`:
  `TuiOptions::switch_env` field + `SwitchHook` re-export.
- `crates/rally/src/commands/mod.rs`: `switch_env_hook()` — reads the
  `Machines` table: `Target::Url` → `Endpoint{url, password}`; `Target::Ssh`
  → `Ok(None)` (no SSH-tunnel helper is wired into the TUI yet). Wired into
  `tui_options()`.
- `crates/rally-tui/src/app/fleet_tests.rs`:
  `enter_on_a_remote_chat_switches_the_environment` and
  `enter_on_a_machine_header_switches_without_a_chat` — enter on a remote
  chat targets the machine (`a.client.base()`), enter on a machine header
  with zero chats switches too, both idempotent on a second call.
- `docs/FLEET.md`: key-table rows updated for the new `enter` behavior.
- Tests: `cargo test -p rally-tui --lib fleet` — 16 passed, 0 failed
  (includes the two new tests; the old read-only-summary and
  local-chat-open tests are unchanged and still pass).
- `cargo check -p rally-tui -p rally` — clean (one pre-existing warning in
  `rally-backend`).
- NOT committed/pushed — pending human validation.

## Phase 33 — The fleet rail fits a split pane (feat/ocd-replace)

**Done.** `ctrl+x e` did nothing at all in a 92-column pane — the common case
of a tmux split. The rail's width gate compared the terminal against
`rail_width() + 64`; `rail_width()` is already clamped to the terminal, so the
threshold was really 42 + 64 = **106 columns**, and `fleet.focus` returns
`false` below it with no message.

- `crates/rally-tui/src/app/fleet.rs`: `fleet_rail()` now asks for
  `SESSION_SIDEBAR_WIDTH + SESSION_CONTENT_MIN_WIDTH` = **42 + 44 = 86**
  columns — the rail at its preferred width beside a readable transcript.
  Comparing against the clamped `rail_width()` was the bug: it lets the rail
  shrink to nothing and still "fit".
- `crates/rally-tui/src/app/fleet_tests.rs`: new
  `fleet_rail_fits_a_ninety_two_column_pane` (exactly the pane size that broke)
  plus the existing `fleet_rail_still_needs_width` (80 columns stays hidden).
- `docs/ENVIRONMENTS.md`: the rail section states the 86-column minimum and
  that below it the chord is silently ignored.
- Tests: `cargo test -p rally-tui --lib fleet` — 17 passed, 0 failed.
- NOT committed/pushed — pending human validation.

## Phase 34 — rally.json becomes rally's primary provider/model config (feat/ocd-replace)

**Done.** The user's requirement: "the provider & models they need to be rally.json bro". rally now owns
`~/.config/rally/rally.json` for provider/model config; `opencode.json` / `opencode.jsonc` stay as
read-only upstream-format fallbacks and are never written.

- `crates/rally-config/src/discovery.rs`: `NAMES` is now primary-first
  `["rally.json", "rally.jsonc", "opencode.json", "opencode.jsonc"]`. Added `LOAD_ORDER`
  (`["opencode.json", "opencode.jsonc", "rally.json", "rally.jsonc"]`) because folds let the last
  document win — a rally file therefore outranks a fallback; `.jsonc` still outranks `.json`.
  Added `WRITE_NAME = "rally.json"`. Project-walk discovery now covers all four candidates.
- `crates/rally-config/src/load.rs`: `load_directory` folds in `LOAD_ORDER`; `update_shell` writes
  only `rally.json` (preserving comments) and leaves opencode files untouched.
- `crates/rally-config/src/policy.rs`: updater policy list now ends with `rally.json` / `rally.jsonc`
  (last decodable wins), after `config.json` and the opencode fallbacks.
- `crates/rally/src/commands/mcp.rs`: `resolve_config_path` checks rally names first (including
  `.opencode/rally.json[c]`) and defaults to `rally.json`; also covers `rally plugin add/remove`.
- `crates/rally-tui/src/app/provider_add.rs` (+ comments in `app/integration.rs`): the custom-provider
  form writes `providers.<id>` to `<config>/rally.json`; the foreign-config hint still only reads
  opencode's directory. `crates/rally-mcp/src/cli.rs`: auth hint names `rally mcp add` / `rally.json`.
- Tests: `rally-config/tests/config.rs` — updated the watch-name expectation and the shell-write
  test (now also asserts an opencode file is untouched), added
  `rally_config_is_primary_and_opencode_files_are_read_only_fallbacks`;
  `rally-backend/tests/api.rs` — the patch-config assertion now reads `rally.json`.
- Docs: `AGENTS.md`, `README.md`, `context.md`, `docs/USAGE.md` (new section),
  `docs/ENVIRONMENTS.md`, `PHASES.md`, `crates/rally-config/README.md`,
  `crates/rally/README.md`. Other compatibility surfaces (`OPENCODE_*`, `.opencode/`,
  `opencode.db` filename) remain unchanged.
- Tests run: `CARGO_TARGET_DIR=$HOME/.cache/rally-target TMPDIR=/var/tmp/rally-tmp cargo test -p
  rally-config --lib` — 156 passed, 0 failed. The same command without `--lib` — 208 passed across
  all targets (lib 156, cli 17, config 34, instruction_fallback 1, doc-tests 0), 0 failed.
- NOT committed/pushed — pending human validation.

## Phase 35 — Centered environment picker, connected-environment rail (feat/ocd-replace)

**Done.** The user's correction: "`ctrl+x e` shouldn't switch to the left panel — it should open
a picker in the middle"; "the left panel shows the connected env that you are in, that's it";
"we don't need to see the new session".

- `crates/rally-tui/src/app/fleet.rs`: `open_env_picker()` builds a **centered** `Select
  environment` dialog (`Body::Select`, `centered = true`) with one row per machine — the connected
  environment first, then every machine in `fleet.snapshot`, each with status (`current`,
  `online`, `offline`, the error reason) and chat count. `j`/`k` are hidden key actions handled in
  `app/input.rs`, so arrows/`j`/`k` move, `enter` submits and `esc` dismisses without touching any
  other picker's bindings. `env_picker_select()` reuses `apply_switch` (now `pub(super)`), so
  `Ok(None)`/`Err` keep their read-only-summary/toast behavior.
- `crates/rally-tui/src/app/commands.rs`: the `fleet.focus` handler no longer toggles
  `fleet.focus` — it calls `open_env_picker()` (still gated by `fleet_rail()`, so the 86-column
  rule from Phase 33 holds). No key or command was removed.
- `crates/rally-tui/src/app/fleet.rs`: `fleet_groups()` now returns only `current_env_group()` —
  the left rail is one header naming the connected environment (the `fleet.env` name) followed by
  that environment's open chats. `fleet_groups_from(snapshot)` still merges for the refresh's
  transition alerts. `FleetRow::NewChat` and its draw arm/`tab_hits` entry are gone: no
  `+ New session` row (new chats stay available via `session.new` / the palette). Chat rows keep
  their `tab_hits`.
- `crates/rally-tui/src/keymap/defs.rs`: `fleet.focus` description is now "Open the environment
  picker".
- `crates/rally-tui/src/app/fleet_tests.rs`: rewrote the rail/merge tests for the single-group
  rail, added picker navigation, switching, `esc`, local-row and width-gate tests.
- Docs: `docs/KEYMAP.md`, `docs/ENVIRONMENTS.md`, `docs/FLEET.md` now describe the always-on
  connected-environment rail, the centered picker, and the removal of the `+ New session` row.
- Tests: `cargo test -p rally-tui --lib fleet` — 21 passed, 0 failed (was 17).
- `cargo check -p rally-tui -p rally` — clean (pre-existing warnings only).
- NOT committed/pushed — pending human validation.

## Phase 36 — the rail shows other machines and their agents again (feat/ocd-replace)

**Done.** The user's correction: "normally if i'm in the local machine my pc i can see the other
machines agents and i can switch to them". The single-group rail from Phase 35 was wrong; the
picker and the other Phase 35 choices stay.

- `crates/rally-tui/src/app/fleet.rs`: `fleet_groups()` again delegates to
  `fleet_groups_from(self.fleet.snapshot.as_ref())` — the local/current group first (named from
  `fleet.env`, falling back to `LOCAL_MACHINE`), then every machine in the snapshot with its
  chats. `enter` on a remote rail chat still goes through `fleet_switch()` → `apply_switch()`
  (no read-only dialog forced ahead of the picker; the read-only summary remains only as the
  no-hook/`Ok(None)` fallback). `ctrl+x e` still opens the centered picker; no `+ New session`
  row; rail width constants and the picker are untouched. Only stale doc comments were updated.
- `crates/rally-tui/src/app/fleet_tests.rs`: renamed/expanded
  `the_rail_shows_local_first_then_every_machine_and_the_picker_lists_them_all`, restored the
  merged-group assertions in the failed-machine, attention-dot, arrow-navigation and painting
  tests, and added `enter_on_a_remote_rail_chat_switches_through_fleet_switch`. The 92-column and
  70-column width tests are unchanged.
- Docs: `docs/ENVIRONMENTS.md`, `docs/FLEET.md`, `docs/KEYMAP.md` now say the rail shows the
  connected environment plus the other machines' agents/chats and that `ctrl+x e` opens the
  picker. The stale 86-column/42-wide text was corrected to the current 74-column gate.
- Tests run: `CARGO_TARGET_DIR=/home/souaib/.cache/rally-target TMPDIR=/var/tmp/rally-tmp cargo
  test -p rally-tui --lib fleet` — 22 passed, 0 failed, 0 ignored (568 filtered out).
- `cargo check -p rally-tui` — clean. `cargo check -p rally-tui -p rally` did **not** complete:
  it fails in `rally-connect` (`E0433` `Value::json!` in `crates/rally-connect/src/http.rs` at the
  time of the run), which is the separate remote-switching-transport work being done elsewhere.
  That crate was not touched here.
- NOT committed/pushed — pending human validation.

## Phase 37 — switching back, honest chat lists, real fleet counts (feat/ocd-replace)

**Done.** Verification of Phase 35/36 found four defects the tests did not cover. The worst one
was a trap: after `enter` moved the TUI to another machine, the picker had no row back, so the
only way out was restarting rally.

- **Switching back was impossible.** `fleet_hook()` filtered this machine's own device out of the
  snapshot (`own`), so the environment the TUI came from was never a peer. Now every device is
  asked, and `FleetSnapshot::local_id` carries the requesting device's id so
  `Fleet::is_current_env()` recognizes its own row and does not draw it twice — the rail still
  shows one header per machine before the switch, and the machine just left becomes a normal
  switch target after it. `switch_env_hook()` also fast-paths the local device straight to its
  `service.json` registration instead of tunnelling a loopback request through the relay.
  `apply_switch()` now refreshes the snapshot, so the group you came from has current chats.
- **Rail groups were polluted with subagent sessions.** The `chat.fleet` answer returned the
  machine's whole session list; scraping's 4 chats drew as 12+ rows. The responder now queries
  with `ParentFilter::Root` — in the query, not after the limit, because 47 of the newest 50 rows
  were children and a post-filter would have reported 3 chats for a machine with hundreds.
  `parse_fleet_machine()` filters again, so a peer on an older build stays readable.
- **Picker counts disagreed with the rail.** `open_env_picker()` counted `self.tabs.len()` (0 after
  a switch) while the rail counted the store; it now uses the same `local_chats()`.
- **Remote groups silently capped at 50.** The fleet request hardcoded `limit: Some(50)` against a
  500 ceiling; it now asks for the default (500). `DEFAULT_FLEET_LIMIT` documents it.

Files: `crates/rally-tui/src/app/fleet.rs` (`FleetSnapshot::local_id`, `is_current_env`,
`parse_fleet_machine`, `open_env_picker`, `clear_switched_state`, `apply_switch`),
`crates/rally-tui/src/app/fleet_tests.rs` (3 regression tests),
`crates/rally/src/commands/mod.rs` (`fleet_hook`, `switch_env_hook`),
`crates/rally-connect/src/chat.rs` (`ChatOp::Fleet` root filter + `DEFAULT_FLEET_LIMIT` +
`fleet_lists_only_root_sessions_and_the_limit_does_not_eat_them`), `docs/FLEET.md`.

Tests run:
- `cargo test -p rally-tui --lib fleet` — **31 passed**, 0 failed (incl.
  `the_machine_you_switched_away_from_stays_a_switch_target`,
  `a_remote_reply_lists_only_root_sessions`, `the_picker_counts_the_same_chats_the_rail_shows`).
- `cargo test -p rally-tui --lib` — **594 passed**, 0 failed, 5 ignored.
- `cargo test -p rally-connect --lib` — **67 passed**, 0 failed.
- Live, 106x47 and 78x24, both machines on the new binary (sha256 `f065fb55…`): rail
  `▾ this machine` + `▾ scraping`; picker `2 chats` / `scraping online · 4 chats`; `enter` on
  scraping → `▾ scraping` + `▾ laptop` (9 chats), picker offers `laptop online · 9 chats`; `enter`
  back → laptop's sessions in the rail and in `ctrl+x l`; no errors either way.
- NOT committed/pushed — pending human validation.

## Phase 38 — the rail separates environments from agent chats (feat/ocd-replace)

**Done.** The user's correction: "we need to separate between the env and the agents chats",
with herdr's rail as the reference — environments listed on their own at the top, a muted
`agents` heading, then the chats.

Before, a machine header and its chats were interleaved, so "where I am / where I could be" and
"what I can open" read as one undifferentiated list.

- `FleetRow` gained `Section(&'static str)` and `AgentMachine(usize)`; `fleet_rows()` now emits
  `environments` heading → one `Machine` row per environment → `agents` heading → per-machine
  `AgentMachine` label → that machine's `Chat` rows (machine sections with neither chats nor an
  error are skipped).
- New `selectable_rows()`: environments **and** chats are selectable; headings never are.
  `fleet_move`, `fleet_open`, `fleet_switch` and `sync_fleet_selection` use it, so the arrow keys
  walk both sections and `enter` on an environment row switches directly (the environment you are
  already on is a no-op that only closes the rail).
- `draw_fleet_rail()` draws section headings with a rule, `●` for the connected environment, `▾`
  for one you can switch to, `·` for one that did not answer, machine names indented above their
  chats, and `•` on the chat the app is currently on.
- Tests: `the_rail_shows_local_first_then_every_machine_and_the_picker_lists_them_all` asserts the
  full new row sequence; `arrows_move_between_chats_and_skip_machine_headers` became
  `arrows_move_through_environments_and_chats_and_skip_headings`; added
  `enter_on_an_environment_switches_to_it` and
  `enter_on_this_machine_environment_just_closes_the_rail`; added `select_chat` / `select_env`
  helpers so tests address rows by id/name instead of a positional index.
- Docs: `docs/ENVIRONMENTS.md` gained "The rail has two sections".

Tests run: `cargo test -p rally-tui --lib fleet` — **33 passed**, 0 failed. Verified live at
106x47 and 78x24: `environments` → `● this machine` / `▾ scraping`, then `agents` → each machine's
chats; switching to scraping repaints `● scraping` / `▾ laptop` with the sections intact.
- NOT committed/pushed — pending human validation.

**Done.** Verification of Phase 35/36 found four defects the tests did not cover. The worst one
was a trap: after `enter` moved the TUI to another machine, the picker had no row back, so the
only way out was restarting rally.

- **Switching back was impossible.** `fleet_hook()` filtered this machine's own device out of the
  snapshot (`own`), so the environment the TUI came from was never a peer. Now every device is
  asked, and `FleetSnapshot::local_id` carries the requesting device's id so
  `Fleet::is_current_env()` recognizes its own row and does not draw it twice — the rail still
  shows one header per machine before the switch, and the machine just left becomes a normal
  switch target after it. `switch_env_hook()` also fast-paths the local device straight to its
  `service.json` registration instead of tunnelling a loopback request through the relay.
  `apply_switch()` now refreshes the snapshot, so the group you came from has current chats.
- **Rail groups were polluted with subagent sessions.** The `chat.fleet` answer returned the
  machine's whole session list; scraping's 4 chats drew as 12+ rows. The responder now queries
  with `ParentFilter::Root` — in the query, not after the limit, because 47 of the newest 50 rows
  were children and a post-filter would have reported 3 chats for a machine with hundreds.
  `parse_fleet_machine()` filters again, so a peer on an older build stays readable.
- **Picker counts disagreed with the rail.** `open_env_picker()` counted `self.tabs.len()` (0 after
  a switch) while the rail counted the store; it now uses the same `local_chats()`.
- **Remote groups silently capped at 50.** The fleet request hardcoded `limit: Some(50)` against a
  500 ceiling; it now asks for the default (500). `DEFAULT_FLEET_LIMIT` documents it.

Files: `crates/rally-tui/src/app/fleet.rs` (`FleetSnapshot::local_id`, `is_current_env`,
`parse_fleet_machine`, `open_env_picker`, `clear_switched_state`, `apply_switch`),
`crates/rally-tui/src/app/fleet_tests.rs` (3 regression tests),
`crates/rally/src/commands/mod.rs` (`fleet_hook`, `switch_env_hook`),
`crates/rally-connect/src/chat.rs` (`ChatOp::Fleet` root filter + `DEFAULT_FLEET_LIMIT` +
`fleet_lists_only_root_sessions_and_the_limit_does_not_eat_them`), `docs/FLEET.md`.

Tests run:
- `cargo test -p rally-tui --lib fleet` — **31 passed**, 0 failed (incl.
  `the_machine_you_switched_away_from_stays_a_switch_target`,
  `a_remote_reply_lists_only_root_sessions`, `the_picker_counts_the_same_chats_the_rail_shows`).
- `cargo test -p rally-tui --lib` — **594 passed**, 0 failed, 5 ignored.
- `cargo test -p rally-connect --lib` — **67 passed**, 0 failed.
- Live, 106x47 and 78x24, both machines on the new binary (sha256 `f065fb55…`): rail
  `▾ this machine` + `▾ scraping`; picker `2 chats` / `scraping online · 4 chats`; `enter` on
  scraping → `▾ scraping` + `▾ laptop` (9 chats), picker offers `laptop online · 9 chats`; `enter`
  back → laptop's sessions in the rail and in `ctrl+x l`; no errors either way.
- NOT committed/pushed — pending human validation.

## Phase 39 — switching environments adopts the target machine's directory (feat/fleet-session-dir)

**Done.** The user's report: after switching to `scraping`, `ctrl+x l` said "Could not load
sessions." The remote chat list existed (`GET /api/session` answered 200); the failure was the
scope: the switched client kept **this PC's** launch directory
(`/home/sohaib/work/personal/rally`) and asked the peer to resolve it
(`GET /api/location?location[directory]=…`), which does not exist there and answers
`404 LocationNotFoundError`. `ctrl+a` (all projects) worked, which confirmed the diagnosis.

- **Adopt a directory the target reported.** `App::switch_directory()` takes the folder of the
  chat being entered, else the machine's newest chat (its path came from the peer's own snapshot).
  `App::adopt_directory()` moves `opts.directory`, the client and the store to it and re-runs
  `sync_location()`, so a new chat, `ctrl+x l` and the catalogs all speak about a path that exists
  on the machine. A machine with no chats falls back to its own default location through the new
  `Client::location_default()` (`GET /api/location` with no directory). Switching back to this
  machine (`FleetSnapshot::local_id`) keeps the launch directory, which is local by definition.
- **Never fail the whole list for a missing dir.** `search_sessions()` now treats a failed
  `location_get()` as "no scope" and asks for the machine's sessions unscoped, instead of
  returning the error that rendered "Could not load sessions.".
- Tests: `switching_to_a_machine_adopts_a_directory_that_machine_reported` (fleet, asserts
  `opts`/client/store move to `/srv/app`) and
  `a_missing_directory_in_the_scope_lists_all_sessions` (catch-up, asserts the
  rows render, the message is gone, and the request carries no `project=`/`directory=`).

Files: `crates/rally-tui/src/app/fleet.rs` (`switch_directory`, `adopt_directory`,
`is_local_machine`, `apply_switch`), `crates/rally-tui/src/app/session_list.rs`
(`search_sessions`), `crates/rally-tui/src/api/mod.rs` (`location_default`),
`crates/rally-tui/src/app/fleet_tests.rs`, `crates/rally-tui/src/app/catchup227_tests.rs`,
`docs/ENVIRONMENTS.md`, `docs/FLEET.md`.

Tests run:
- `cargo test -p rally-tui --lib` — **598 passed**, 0 failed, 5 ignored.
- `cargo test --workspace --no-fail-fast`: all other targets passed; 3 known pre-existing failures
  (`-p rally --bin rally` stale wizard golden, `-p rally-codemode --test stdlib_number` and
  `--test upstream_replay` libm ULP/Date differences) — unrelated to this phase.
- NOT committed/pushed — pending human validation.

## Phase 40 — the rail is a live board: active chats, a model subline, a content-fitted width (feat/fleet-session-dir)

**Done.** Three user reports about the left rail, plus the wire field they needed.

- **Only active chats.** The rail listed every chat that had ever existed. A chat is now active
  when a turn is running, something waits on the user (approval or question), it finished and has
  not been read, or it is a local chat open in a tab; everything else is history and is not drawn.
  The rule lives once, in `FleetChat::is_active(&[String])`, and `App::fleet_groups()` applies it —
  `fleet_groups_from()` stays the unfiltered merge, because `remote_alerts()` diffs consecutive
  snapshots and must still see the poll where a chat stops being active. A machine with no active
  chat gets no `AgentMachine` header; with nothing active anywhere the `agents` heading is omitted
  too (a machine that failed still keeps its row with its reason), and the `environments` list
  always stays. The picker keeps the machine's real total and appends the active count
  (`online · 12 chats · 3 active`).
- **The model and cost moved under the chat.** `FleetRow::ChatMeta(usize, usize)` is emitted right
  after each `Chat` row (only when there is a model or a cost), drawn indented to the title's
  column and muted, and never selectable or a mouse hit target — `selectable_rows` only accepts
  `Machine`/`Chat`, so `fleet_move`/`fleet_open`/`fleet_switch`/`sync_fleet_selection` and the
  draw's selection arithmetic needed no change. `SUFFIX_MIN_TITLE` and the right-aligned suffix are
  gone.
- **The width fits the content.** `FleetRow`-driven `fleet_content_width()` measures the longest
  visible line (machine names, headings, titles, model sublines) plus margins; `App::rail_width()`
  returns `clamp_rail(that.max(22))` while `rail_auto` is on, else the dragged `rail_pref`. It is
  computed from the content, never from the drawn frame, so it cannot oscillate. Dragging the
  handle sets `rail_auto = false` and stores the width; double-clicking the handle returns to auto.
  `verticalTabsWidthAuto` is persisted beside `verticalTabsWidth` in the `layout` keyed store (an
  older store without it, holding a non-default width, loads as manual). The 74-column gate is
  unchanged: below it the rail stays hidden rather than crowding the transcript, and
  `clamp_rail` keeps `SESSION_CONTENT_MIN_WIDTH` whenever the rail is drawn.
- **`viewed` on the wire.** The `chat.fleet` responder now sends `"viewed": time.viewed.unwrap_or(0)`
  inside `time` (additive; number-not-null like `busy`/`idle`), and `remote_status()` uses the same
  `idle > viewed` rule as `local_chat()` — previously every finished remote turn was unread forever,
  so nothing would ever leave a remote machine's rail. A peer older than the field sends no `viewed`;
  that deserialises to `None` and is deliberately read as "cannot tell", i.e. unread/active, so a
  finished chat does not vanish because the peer is old.

Files: `crates/rally-tui/src/app/fleet.rs` (`FleetChat::is_active`, `FleetRow::ChatMeta`,
`fleet_rows`, `fleet_content_width`, `remote_status`, `App::fleet_groups`, `open_env_picker`,
`draw_fleet_rail`), `crates/rally-tui/src/app/tabs.rs` (`rail_width`, `fleet_auto_width`,
`save_rail_width`, the rail resize/double-click), `crates/rally-tui/src/app/mod.rs` (`rail_auto`,
loading `verticalTabsWidthAuto`), `crates/rally-connect/src/chat.rs` (`ChatOp::Fleet` responder),
`crates/rally-tui/src/app/fleet_tests.rs`, `docs/FLEET.md`, `docs/ENVIRONMENTS.md`.

Performance of the per-frame path (the rail is redrawn continuously, so both `fleet_rows` and
`fleet_content_width` run every frame):

- `App::fleet_groups()` filters **while building** rather than retaining afterwards, through one
  shared merge (`fleet_groups_where`). The active test is the free function `chat_is_active`,
  which `FleetChat::is_active` also calls, so the "one definition" rule still holds — but a chat
  that is history never has its title, model or pending permissions cloned first. `remote_status`
  is computed once and handed to `remote_chat` instead of being recomputed inside it.
- `fleet_content_width` measures `&str` and never formats: the meta row's width comes from
  `meta_width` (model width + cost width + separator) instead of a `fleet_suffix` string per chat.
- `fleet_rows` sizes its `Vec` up front (`2 + machines*2 + chats*2`) and pushes in one pass;
  `selectable_rows`/`chat_rows` stay lazy `collect`s of indices.
- `is_active` takes `&[String]` and compares `&String` against `&str` by deref; `fleet_groups`
  borrows `self.tabs` (`as_slice`) instead of cloning it.

Tests: all in `crates/rally-tui/src/app/fleet_tests.rs` unless noted.
- Updated: `the_rail_shows_local_first_then_every_machine_and_the_picker_lists_them_all` (expects
  the `ChatMeta` rows, the 6 selectable rows), `the_picker_counts_the_same_chats_the_rail_shows`
  (`3 chats · 1 active`), `arrows_move_through_environments_and_chats_and_skip_headings`,
  `a_store_session_without_a_tab_is_listed_and_can_be_opened`,
  `after_switching_the_rail_*`, `the_wire_reply_parses_leniently` fixtures (idle sessions now
  carry `viewed`).
- New: `only_active_chats_are_on_the_rail`, `the_rail_never_shows_an_empty_agents_section`,
  `the_model_subline_is_under_the_title_and_never_selectable`,
  `the_model_subline_counts_toward_the_rail_width`,
  `the_rail_width_fits_the_content_and_is_clamped`,
  `a_remote_chat_is_unread_only_while_viewed_lags_idle`.

Tests run (`TMPDIR=/var/tmp/rally-tmp CARGO_TARGET_DIR=$HOME/.cache/rally-target`):
- `cargo test -p rally-tui --lib -- fleet` — **50 passed**, 0 failed (the file also carries the
  env-workspace tests of the phase above, hence more than this phase's own count).
- `cargo test -p rally-tui --lib` — **634 passed**, 0 failed, 5 ignored.
- `cargo test -p rally-connect --lib` — passed for every chat/fleet test; the two `http::tests::*`
  streaming tests fail on another agent's in-flight `http.rs` cursor work in this same worktree,
  not on this phase's single `"viewed"` key.
- `cargo clippy -p rally-tui --all-targets --no-deps` — no warnings whose span is in this phase's
  code. The warnings still reported in `fleet.rs` (`SwitchHook`'s `Arc<dyn Fn …>` type, line 159)
  and in `fleet_tests.rs` (`assert_eq!(x, true)`, line 802) predate this phase.
- NOT committed/pushed — pending human validation.

## Phase 41 — the usage dashboard tells the truth (feat/fleet-session-dir)

**Done.** Three reports against the Usage view, all of them "the number is right but the
picture lies".

- **The cost column printed tokens.** `render_table` passed `money(*value)` in *both* metric
  branches, so a cost cell showed a token count and a token cell showed money. The two value
  columns are now independent of the sort metric: `COST` is always `money(row.cost)` and
  `TOKENS` is always `compact(row.tokens)`, while `share` alone follows `Metric`. `Row::value`
  stays the only place the metric chooses a series.
- **"Past 24h" was bucketed by day.** `Range::past_24h` collected a day series, so the 24h view
  showed one or two fat bars and hid the whole point of the range. `usage::buckets` now builds
  **hourly** buckets when the range is one day (`hourly()`, 24 slots, oldest first, labelled
  `YYYY-MM-DD HH:00`) and day buckets otherwise; `UsageView.hourly` records which, the panel
  title follows it ("Hourly processed tokens" / "Daily processed tokens"), the x-axis ticks read
  `14:00` instead of `11-22`, and the day drill-down lists hour rows for that range.
- **The chart drew as a striped slab.** `chart::grid` gave every bucket exactly one column, so a
  24-bucket series was a solid block of `█` with no readable height. Each bucket now owns an equal
  column *slot*: when there is room for a gutter (`width >= 2 * buckets`) the bar is centred and
  capped at `MAX_BAR` (4) columns, so 2, 3 or 7 buckets read as separate bars; with more buckets
  than half the width every column samples a bucket and the bars touch, like a dense area chart.
  A bar is a `▀` cap over a `█` body, so height is what the eye reads, and `axis_max` still
  rounds the top to a readable 1/2/2.5/5 × 10^n value.

Files: `crates/rally-tui/src/ui/usage_view.rs` (`render_table`, `x_label`, `render_chart`,
`rows_of`, `Row::value`), `crates/rally-tui/src/app/usage.rs` (`buckets`), `crates/rally-tui/src/ui/chart.rs`
(`grid`, `MAX_BAR`), `crates/rally-core/src/provider_usage.rs` (`hourly`), `crates/rally-core/src/usage.rs`.

Tests (`TMPDIR=/var/tmp/rally-tmp CARGO_TARGET_DIR=$HOME/.cache/rally-target`):
- `cargo test -p rally-tui --lib -- usage` — **37 passed**, 0 failed. New/updated:
  `the_breakdown_cost_column_shows_cost_in_tokens_mode`,
  `a_breakdown_row_keeps_its_own_cost_and_tokens_under_every_metric`,
  `an_hourly_series_renders_clock_ticks_and_hourly_day_rows`,
  `dump_dashboard_at_120x40` (the golden frame).
- `cargo test -p rally-tui --lib` — **621 passed**, 0 failed, 5 ignored.

## Phase 42 — import runs on the connected environment, over the relay (feat/fleet-session-dir)

**Done.** `/import-app` imported the *wrong machine's* chats after an environment switch, because
the gate that decided "is the import local?" read `opts.local_server` — a launch flag that stays
`true` after a switch.

- **Two rally-owned endpoints.** `GET /api/rally/import/sources` lists the importable apps on the
  machine that serves the request; `POST /api/rally/import` runs the import there. Both live under
  `/api/rally/*`, outside the upstream-compatible spec routes, so they cannot collide with a
  future upstream endpoint; a test asserts the spec routes are untouched.
- **The `local_server` gate is deleted, not patched.** There is one transport for every
  environment: the TUI's ordinary HTTP client, which already goes through the relay-backed
  loopback proxy for a remote environment. `import.rs` therefore has no local-special branch —
  the same code imports this machine's history when you are local and `scraping`'s when you have
  switched.
- **The server side is pluggable.** `RallyApi` in `rally-server` is a small trait; `rally-backend`
  implements it with `Engine` and the real importer. A server that registers no importer answers
  **501**, not 404, and an older build with no route answers **404**; both are read by
  `too_old_message()` as "that machine's rally is too old to import chats — upgrade it", which is
  a different thing from a genuine `500`.
- **Local-only actions stay local.** `App::on_this_machine()` = `opts.local_server &&
  fleet.env.is_none()` — neither half is enough alone — and `input.rs` uses it to decide whether a
  pasted attachment may advertise its path (a peer cannot read this terminal's filesystem).
- **The import writes the database the server has open.** `Engine::import_run` takes the
  destination from `self.app.global`, the `Global` the server was built with, instead of
  re-resolving `Global::resolve()` from the environment (that helper, `rally_import::dest`, is gone
  with its last caller). A path is rendered with `to_string_lossy` rather than `display()`: it is
  only ever shown, and a non-UTF-8 path must not fail the listing.

Files: `crates/rally-server/src/rally_api.rs` (new), `crates/rally-backend/src/rally_import.rs` (new),
`crates/rally-server/tests/rally_api.rs` (new), `crates/rally-server/src/{app,lib,router,server}.rs`,
`crates/rally-backend/src/lib.rs`, `crates/rally/src/serve.rs`,
`crates/rally-tui/src/api/{mod,types}.rs`,
`crates/rally-tui/src/app/{import.rs,import_tests.rs,input.rs,mod.rs}`, `docs/USAGE.md`
("Importing chats from another app").

Tests:
- `cargo test -p rally-server --test rally_api` — **6 passed**: the camel-case wire shape, auth,
  a failure carrying the implementation's reason, 501-not-404 when no importer is registered,
  `a_malformed_body_is_400_when_an_importer_exists_and_501_when_it_does_not` (a peer with no
  importer must never answer `400`), and the spec routes undisturbed. The whole crate passes too
  (57 lib, 35 `api`, 6 `rally_api`, 5 `schema`, 8 `stream`), so `/api/missing` is still an empty
  `404` beside the extras.
- `cargo test -p rally-backend --lib -- rally_import` — **5 passed**: both mappings, the camel-case
  wire shape (`reason` omitted, not `null`), and `a_non_utf8_path_is_rendered_without_panicking`.
- `cargo test -p rally-tui --lib -- import` — **12 passed**, including
  `on_this_machine_is_false_after_a_switch` and `a_pasted_attachment_advertises_its_path_only_on_this_machine`.
- `cargo build -p rally` — clean, which is what proves the `ServerOptions.rally` site in
  `serve.rs` (and every other initializer) still compiles.

## Phase 43 — a request can never carry more images than the provider allows (feat/fleet-session-dir)

**Done.** A chat could wedge itself permanently: every turn replays the whole transcript, so once
a session had read nine screenshots, a gateway answering `400 too_many_images — At most 8 images
per request` rejected it on every turn, forever, with no way out but `/compact`.

- **One seam, before protocol lowering.** `images::limit_images()` runs inside
  `compile::prepare_request`, which every protocol lowers afterwards (chat, responses, anthropic
  messages, mistral, bedrock converse, gemini, the AI SDK bridge). The cap is therefore enforced
  once, not in each `lower_media`. It runs **before** the cache policy places breakpoints, so a
  marker never lands on a part that is about to be replaced.
- **The newest images survive.** The oldest `n - cap` images are replaced in place with
  `[image omitted: <name>]` (or the media type when there is no name), so the model knows what it
  lost and that it can read the file again. Order is preserved and nothing but images is touched.
- **Both image shapes are covered**: a `ContentPart::Media` becomes a text part, and an image
  inside a `ToolResult` becomes a text item *within* the result, so the tool result keeps its
  text and its identity.
- **Default 8, overridable per model.** `Compatibility::max_images` (serde-defaulted, merged like
  every other field, carried through `catalog_compatibility`) overrides
  `images::DEFAULT_MAX_IMAGES`. Eight is the strictest limit seen in the wild; a model that
  allows more raises it in config.
- Non-image media (PDF, video, audio) is never counted or elided.

Files: `crates/rally-ai/src/images.rs` (new), `crates/rally-ai/src/{compile,lib,media,types}.rs`,
`crates/rally-ai/src/catalog/types.rs`, `crates/rally-ai/tests/media_recorded.rs`,
`docs/COMPATIBILITY.md`.

Tests:
- `cargo test -p rally-ai --lib -- image` — **14 passed**: under the cap is a no-op, 10 images
  keep the newest 8 and name the oldest two, a mixed message keeps its text, tool-result images
  are stubbed in place, a stub falls back to the media type, non-image media is untouched, a zero
  cap elides everything, the count never exceeds the cap for any combination, and
  `prepare_request` honours both the declared and the default cap.
- `cargo test -p rally-ai --lib` — **108 passed**, 0 failed, 1 ignored.

## Phase 44 — a relayed stream is one continuous SSE body (feat/fleet-session-dir)

**Done.** `event stream disconnected error="error decoding response body"`: a relayed
`ChatOp::Http` stream was answered in batches, so an event that arrived between two chunk requests
was dropped and the consumer's SSE decoder saw a malformed body.

- **The requester owns a cursor, not a batch.** `HttpReply` gained `done`, `stream_id` and
  `cursor`, all serde-defaulted so a pre-streaming peer still reads as "this reply is the whole
  answer" (`done` defaults to `true`, which is exactly what such a peer meant).
- **The responder keeps unread bytes, not history.** `StreamState` tracks `base` plus the unread
  buffer; `take_chunk` drops an acknowledged prefix, so the buffer tracks what has not been read
  rather than everything since the stream began.
- **A bogus cursor is refused, never clamped.** A cursor past the end, or one before `base` (the
  buffer trimmed past it, so events would be skipped invisibly), is an error; the requester then
  restarts the stream and re-reads from `server.connected` instead of losing frames. Cursor
  arithmetic goes through `saturating_add`/`checked_sub`, never an `as` cast.
- **A vanished requester releases the socket.** `close_stream` drops the session when the TUI goes
  away for good, so a dead TUI cannot leak an upstream connection on the peer.
- **The requester never holds a lock across an await** in the session/cursor map: the guard is
  taken, the map is touched, the guard is dropped, and only then does the code wait on
  `rx.changed()` with a deadline.

Files: `crates/rally-connect/src/chat.rs` (`ChatOp::Http` fields, `chat.fleet` `viewed`),
`crates/rally-connect/src/http.rs` (`StreamState`, `take_chunk`, `HttpReply`, `close_stream`, the
responder loop), `crates/rally-connect/Cargo.toml`.

Tests:
- `cargo test -p rally-connect --lib` — **78 passed**, 0 failed. The decisive one is
  `http::tests::an_event_between_chunks_is_not_lost` (an event emitted while the requester is
  between two chunk requests is still delivered, and every chunk is a slice of one continuous
  `text/event-stream` body), alongside `a_large_body_is_sliced_at_the_frame_cap`,
  `a_closed_stream_releases_the_responder_session`, `http_op_without_a_bridge_answers_with_an_error`
  and `proxy_round_trips_a_request_through_the_relay` (the real `ChatOp::Http` sealing and poll
  loop through a live relay).

## Phase 45 — every environment keeps its own workspace (feat/fleet-session-dir)

**Done.** Switching environments used to *destroy* the workspace you left. `apply_switch` called
`clear_switched_state()`, which reset tabs, the open route, scroll, drafts and the rail's cursor,
and nothing ever put them back: coming back to `scraping` gave you an empty, Home-only screen, so
the two machines could not really be worked as two environments.

- **Snapshot out, restore in.** `clear_switched_state()` still does what it always did (it is the
  fallback for an environment with nothing saved), and two new halves sit around it:
  `App::save_workspace()` reads the workspace of the environment being left *before* the endpoint
  moves, and `App::restore_workspace()` puts back the one being entered *after* the target's
  session page is adopted (`adopt_switched_sessions`). The saved value waits in `Fleet::restore`
  between the two.
- **`EnvWorkspace`** (`crates/rally-tui/src/app/fleet.rs`) holds tabs (ids, in order), the open
  chat, drafts by session id (`""` is the Home composer), scroll per session, the rail's cursor by
  chat id and the rail scroll, plus the directory the environment was working in. Every field is
  `#[serde(default)]` (the struct carries `#[serde(default)]` too), so a file from an older build —
  or one written when the struct had fewer fields — loads as "this much is remembered", never as a
  parse failure. `saved` is deliberately not stored: rendered rows are large, and a cache from
  another server is the bug the reset prevents.
- **Keyed by identity, not position.** The entry key is the machine's relay device id
  (`Fleet::env_key`), with the fixed key `local` for this machine and for a plain `--server`. A
  rename does not strand a workspace, an index never points at a different machine, and each key is
  written independently — a machine that has gone away, or a corrupt entry, cannot damage the rest.
  `Fleet::local_key` keeps this machine's device id from every snapshot that named one, so a
  refresh without `local_id` cannot re-key the local environment under its device id. The id is run
  through `env_store_key`, because `KeyedStore` **silently ignores** a key its regex rejects — an
  unusual hostname in a device id would otherwise disable the feature with no error anywhere.
- **Local UI state, on this machine only.** Stored in `<state>/<channel>/tui/environments.json` via
  the existing `KeyedStore` (`self.keyed.update(ENV_STORE, …)`), the same store `layout` uses. It is
  never sent to the peer and never written into another machine's storage. `save_tabs` now skips
  the directory-keyed `tabs` store whenever the app is on a switched environment
  (`env_key() != LOCAL_ENV_KEY`), so a peer's session ids are not keyed by a peer path where a local
  project at that path could open them.
- **The server is the authority.** `restore_workspace` collects the ids the target server just
  reported and keeps a tab, an open chat, a draft or a scroll position only when its session is in
  that set (children resolve to their root). Anything else is dropped with a `debug` log and no
  toast — a chat deleted on that machine is not an error. That is also what makes a stale id from
  another environment unopenable here.
- **Nothing is saved over a restore that has not landed.** If the peer's session page never arrives
  (or the user quits first), `fleet.restore` is still pending and `save_workspace` returns without
  writing: the cleared screen belongs to nobody and would otherwise erase the workspace waiting to
  be restored.
- **The prompt never travels.** `clear_switched_state` now resets the editor, prompt history and
  autocomplete, so a draft typed on one machine cannot be submitted to another. The restored
  workspace's Home draft is put back explicitly.
- **A stale async result cannot cross.** `Fleet::switch_epoch` is bumped on every switch and the
  session-page callback only adopts when the epoch still matches, so switching A → B → C while B's
  page is in flight cannot put B's sessions into C's store.
- **The remembered directory is checked before reuse.** A saved folder is only adopted for a peer
  when that peer still reports a chat there (`peer_has_directory`): this machine cannot stat a peer
  path, so that report is the only proof the folder exists, and adopting a gone one would leave the
  location screen stuck on "Choose directory". Coming back to this machine puts the **launch
  directory** back (`Fleet::launch_dir`), because the peer's path adopted on the way out means
  nothing here — whether or not a workspace was saved.
- **Saved on switch and on exit.** `apply_switch` saves before it mutates the endpoint;
  `Tui::run` saves once after the event loop when a fleet is configured, so a plain quit keeps the
  current environment's workspace too.

Files: `crates/rally-tui/src/app/fleet.rs` (`EnvWorkspace`, `ENV_STORE`, `LOCAL_ENV_KEY`,
`Fleet::{restore, local_key, launch_dir, switch_epoch}`, `env_key`, `local_env_id`, `workspace`,
`save_workspace`, `load_workspace`, `restore_workspace`, `clear_switched_state`,
`apply_switch`, `peer_has_directory`), `crates/rally-tui/src/app/mod.rs` (`save_tabs`,
`App::new`), `crates/rally-tui/src/lib.rs` (save on exit),
`crates/rally-tui/src/app/fleet_tests.rs`, `docs/FLEET.md`, `docs/ENVIRONMENTS.md`.

Tests (`TMPDIR=/var/tmp/rally-tmp CARGO_TARGET_DIR=$HOME/.cache/rally-target`):
- `cargo test -p rally-tui --lib -- fleet` — **52 passed**, 0 failed. New:
  `switching_away_and_back_restores_the_tabs_open_chat_scroll_and_drafts`,
  `each_environment_keeps_its_own_workspace_and_nothing_bleeds`,
  `a_tab_the_target_server_no_longer_has_is_dropped_and_the_rest_restore`,
  `a_fresh_environment_with_nothing_saved_is_cleared_then_adopted`,
  `switching_environments_keeps_every_user_preference`,
  `an_unreadable_workspace_degrades_to_nothing_saved`,
  `a_workspace_is_keyed_by_machine_id_not_name_or_index`,
  `switching_inside_an_environment_never_writes_tabs_keyed_by_a_peer_directory`,
  `a_pending_restore_is_never_overwritten_by_the_workspace_it_is_waiting_for`,
  `coming_back_to_this_machine_restores_its_own_launch_directory`,
  `a_hostile_device_id_still_produces_a_key_the_store_accepts`,
  `a_corrupt_environment_store_is_not_overwritten_with_one_entry`.
- `cargo test -p rally-tui --lib` — **634 passed**, 0 failed, 5 ignored. One run in three hit the
  known timing flake `app::perf::perf_flood_keys_responsive` (a frame-budget test, unrelated to
  this work); it passes alone and in the following full run.
- `cargo clippy -p rally-tui --all-targets` — no warnings or errors from `fleet.rs`,
  `fleet_tests.rs`, `app/mod.rs` or `lib.rs`. (The workspace-wide `rally-codemode` lint error in
  `stdlib/math.rs` is pre-existing and untouched here.)
- NOT committed/pushed — pending human validation.

## Phase 46 — ctrl+N and ctrl+1…9 reach active chats on any machine (feat/fleet-session-dir)

**Done.** The last piece of the cross-machine story: `ctrl+N` cycled local tabs only, so an
active chat on `scraping` was unreachable without going through the rail by hand.

- **One numbered list.** `App::fleet_targets()` flattens `fleet_groups()` — the same filtered,
  active-only list the rail draws — into `FleetTarget { chat, machine }`, this machine's active
  chats first (newest first), then each remote machine in snapshot order with the rail's own chat
  order. It is built **once per keypress**, not per chat, and it is derived from `fleet_groups()`
  rather than merged a second time, so the rail and the numbered keys cannot disagree about what
  is active or in what order.
- **`ctrl+N` cycles, `ctrl+1…9` jump.** Both address that one list. The action is chosen by
  `chat.machine.is_none()`: a local chat goes through `navigate(Route::Session(id))` (open the
  tab, exactly like the rail's `enter`); a remote chat goes through
  `apply_switch(&machine, Some(&chat))` — the same path `enter` uses, including the environment
  switch, the per-environment workspace save/restore from Phase 45, and directory adoption.
  `fleet_activate()` is shared by all three, so there is no second switch implementation.
- **A stroke layer, not a keybinding.** `fleet_shortcut(&Stroke)` runs in `on_key` *after* every
  modal layer (dialog, autocomplete, permission, form, composer, tab menu, panel, rail) and
  *before* the keybinding table, so each of those keeps its key while open and the fleet only
  claims a bare `ctrl+N` / `ctrl+digit` that nothing else matched. `keymap/defs.rs` already bound
  `ctrl+n` to three different things and `session.tab.select.N` to `<leader>N,ctrl+N`; adding a
  fourth binding there would have been a conflict, so nothing was rebound and **no existing action
  moved**. `<leader>1…9` and `ctrl+0` still select session tabs, keeping the two numberings
  separate.
- **Nothing is taken when it would be wrong.** The layer returns "not mine" unless ctrl is held
  with no alt/super/hyper, the fleet is on *with another machine present*, the route is not a
  plugin's, and nothing modal is up. A fleet with no other machine leaves `ctrl+n` and the digits
  exactly as they were, which is why the old behaviour still has a test.
- **Wrapping and bounds cannot panic.** `cycle_next()` is a pure function with three cases: `None`
  for an empty list, `0` for a position that has gone stale, else `i + 1` or wrap to `0`. The wrap
  is a boundary test rather than `(i + 1) % len`, so there is no addition that can overflow and no
  modulo with a divisor to argue about. `ctrl+digit` uses `checked_sub(1)` + `nth`, so an
  out-of-range slot is a silent no-op instead of a panic.
- **The list after a switch is the machine you landed on.** A switch clears the store, so the next
  `ctrl+N` is computed from that machine's freshly adopted chats — never from a stale snapshot.

Files: `crates/rally-tui/src/app/fleet.rs` (`FleetTarget`, `fleet_targets`, `fleet_current_target`,
`fleet_next`, `fleet_jump`, `fleet_shortcut`, `fleet_activate`, pure `cycle_next`,
`fleet_has_other_machine`, `fleet_open` reusing `navigate`), `crates/rally-tui/src/app/input.rs`
(the one `fleet_shortcut` layer in `on_key`), `crates/rally-tui/src/app/fleet_tests.rs`,
`docs/FLEET.md`.

Tests (`TMPDIR=/var/tmp/rally-tmp CARGO_TARGET_DIR=$HOME/.cache/rally-target`):
- `cargo test -p rally-tui --lib -- fleet` — **62 passed**, 0 failed. New:
  `ctrl_n_reaches_the_next_active_chat_on_another_machine`,
  `ctrl_n_wraps_from_the_last_entry_back_to_the_first`,
  `ctrl_n_never_targets_a_history_chat`,
  `a_machine_with_no_active_chats_contributes_nothing_to_the_numbering`,
  `ctrl_digits_address_the_same_list_ctrl_n_cycles_and_out_of_range_is_a_no_op`,
  `with_only_local_chats_ctrl_n_and_the_digits_keep_todays_behaviour`,
  `cycle_next_wraps_and_never_indexes_out_of_range`,
  `the_fleet_keys_never_take_ctrl_n_from_an_open_dialog`,
  `leader_digits_still_select_session_tabs_and_ctrl_0_is_still_tab_ten`,
  `with_the_fleet_off_ctrl_n_and_the_digits_are_untouched`.
- `cargo test -p rally-tui --lib` — **644 passed**, 0 failed, 5 ignored.
- `cargo clippy -p rally-tui --all-targets` — 0 errors, and no new warnings from `fleet.rs`,
  `input.rs` or `fleet_tests.rs` (the `SwitchHook` type-complexity and `assert_eq!(…, true)` hits
  are pre-existing, unchanged lines).

## Phase 47 — the rail is live only, the stream follows a switch, and a finish actually notifies (feat/fleet-session-dir)

**Done.** Four defects the user hit while using the fleet for real work, each reproduced before it
was fixed.

- **The rail lists only what is live.** `chat_is_active` ended with
  `machine.is_none() && open_local.iter().any(|id| id == id)`, so *any* local chat with a tab open
  stayed on the rail forever, however long ago it finished. The rule is now busy **or** waiting
  (a pending permission) **or** unread, and the open-tab clause is gone. Because `unread` is
  `idle > viewed`, a finished chat removes itself the moment it is read — "I finished with it, so
  it disappears" needs no special case — while a chat that just finished still shows once, so a
  completion is never swallowed. Everything parked is reachable from `session.list` (`ctrl+x l`).
  Signatures narrowed with the rule: `FleetChat::is_active()` and `chat_is_active(status)` no
  longer take `open_local`, `id` or `machine`, and `fleet_groups_where`'s `keep` is now
  `Fn(&TabStatus) -> bool`. A rail with no live chat at all keeps its environments and gains one
  muted, never-selectable `FleetRow::Hint` ("nothing running · ctrl+x l for all chats");
  `sync_fleet_selection` clamps before its id lookup so a chat that just left cannot leave the
  cursor past the end.
- **A finished chat keeps its spinner after an environment switch.** `tab_status` read
  `store.is_running` — the in-memory `active` map — which `clear_switched_state` empties. The
  persisted pair is now authoritative too: `is_turn_running(s)` (`time.busy > time.idle`) is one
  shared predicate used by `tab_status`, `local_status` and `remote_status`, so the three sites
  cannot drift, and `apply_switch` re-fetches the new server's active set (`sync_switched_active`,
  epoch-guarded like its sibling) to repopulate the map. The fallback is strictly additive: an
  in-memory "running" is never downgraded.
- **`GET /api/event` never followed a switch.** The stream was spawned once in `lib.rs` and its
  handle dropped; `set_endpoint` moved every *new* request but the established SSE socket stayed
  on the server we had left, and a busy server never trips the 45 s idle watchdog. The TUI was
  proven to hold exactly one connection — to the *local* service — while the rail claimed
  `scraping`. `Client` now carries a `watch` generation bumped inside `set_endpoint`, `connect`
  `select!`s on it beside the watchdog and the socket, and a new `Outcome::EndpointChanged`
  reconnects immediately with no backoff and no fabricated error. The loop also records the
  generation it resolved the local service hook for and skips that hook once a switch has moved
  the stream, which previously would have dragged the client back to the local machine.
- **A finish produced no desktop notification, locally or remotely.** Two independent causes.
  Delivery was only an OSC 777 / OSC 9 escape written to stdout, and the user's terminal (`st`)
  has no handler for either — proven by writing both to a live pane's tty and observing dunst's
  history unchanged, while `notify-send` incremented it at once. Separately `should_raise` was
  `focused != Some(true)`: `st` does report focus (`CSI ?1004`, tmux `focus-events on`), so every
  alert was suppressed while the window had focus. `desktop()` now spawns `notify-send` (urgency
  `critical` for errors) and OSC remains the fallback for terminals without a notifier, skipping
  it when the spawn succeeded so a capable terminal does not ring twice. `should_raise` gained a
  `viewing` flag: silent only when focused **and** the finished session is the one on screen, so
  a focused window showing another chat notifies. `notify` takes the event's session id for that.
  A test-only guard (`cfg!(test)` plus `RALLY_NO_DESKTOP_NOTIFY`) keeps the suite from spawning
  real notifications, which the fuzz fixtures had started doing: `dbus-monitor` saw 31
  `org.freedesktop.Notifications.Notify` calls during `cargo test -p rally-tui fuzz` before the
  guard and 0 after.
- **Two hot-path costs found by the `rust-skills` audit.** The relay reply-poll loop re-fetched the
  account's whole device list once per iteration (~27 round trips for one 8 s request), and
  `rally-connect` built a fresh `reqwest::Client` per call (a TLS handshake per poll); the list is
  now fetched once before the loop — a hard failure stays a hard failure, since no frame can be
  verified without keys — and one `OnceLock<reqwest::Client>` is shared. `marked.rs` compiled five
  regexes per table cell on every incremental lex; they are `Lazy` statics now. `parse::json`'s
  single-input branch had two identical arms, returning `Some({})` for an empty record where its
  doc promises `None`; the branch is gone and the general path answers both.

Files changed (this phase): `crates/rally-tui/src/app/fleet.rs`,
`crates/rally-tui/src/app/fleet_tests.rs`, `crates/rally-tui/src/app/tabs.rs`,
`crates/rally-tui/src/app/mod.rs`, `crates/rally-tui/src/attention.rs`,
`crates/rally-tui/src/api/mod.rs`, `crates/rally-tui/src/api/sse.rs`,
`crates/rally-tui/src/mini/marked.rs`, `crates/rally-ai/src/json.rs`,
`crates/rally-connect/src/chat.rs`, `crates/rally-connect/src/client.rs`,
`docs/FLEET.md`.

Tests (`TMPDIR=/var/tmp/rally-tmp CARGO_TARGET_DIR=$HOME/.cache/rally-target`):
- `cargo test -p rally-tui` — **664 passed**, 0 failed, 5 ignored. New: the live-only rail
  (`a_finished_read_chat_is_not_on_the_rail_even_with_a_tab_open`,
  `an_unread_finished_chat_stays_on_the_rail_until_it_is_read`,
  `a_chat_with_a_pending_permission_stays_on_the_rail_even_when_idle`,
  `every_environment_is_still_listed_when_nothing_is_running`,
  `sync_fleet_selection_clamps_when_the_chat_it_was_on_disappears`), the switch
  (`a_running_chat_open_as_a_tab_stays_busy_after_an_environment_switch`,
  `the_switched_servers_active_set_repopulates_a_tabs_spinner`), the stream
  (`a_connection_switch_reconnects_without_waiting_for_the_idle_watchdog`,
  `a_normal_disconnect_still_takes_the_retry_backoff_path`,
  `the_local_reconnect_hook_is_skipped_once_a_switch_moved_the_stream`,
  `a_silent_stream_is_still_reported_as_stalled`) and attention
  (`a_focused_window_still_notifies_for_another_chat`,
  `a_focused_window_showing_the_finished_chat_stays_silent`,
  `desktop_notifications_are_always_suppressed_in_tests`).
- `cargo test -p rally-connect` — 80 passed, 0 failed. `cargo test -p rally-ai` — lib 112 passed,
  0 failed, plus integration suites green.
- `cargo test --workspace --no-fail-fast` — **3366 passed, 6 failed, 14 ignored**. The six are the
  pre-existing upstream/golden failures already recorded for this branch and unchanged by this
  work: `cli::wizard::tests::upstream_transcripts`, `rally-codemode`'s `math`,
  `sampled_formatting_and_math`, `upstream_2_3_0_executions_replay`,
  `upstream_2_3_1_executions_replay`, `upstream_executions_replay_exactly`.
- Each new regression test was proved to fail with its fix reverted, and the file restored
  byte-for-byte afterwards.
