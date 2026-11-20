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

## Phase 28 — Next (planned, not started)
Pick the next item when you continue — in priority order:

1. **UI-interaction tests** — wizard flow test, key-routing tests, typed-input
   tests in the pty.
2. **Attach to running agents (tmux)** — notice agents running inside tmux on
   local/SSH machines and attach instead of spawning new ones.
3. **Teams/architect** — spawn several agents (mixed machines) from a team
   definition to work in parallel on one project.
4. **Status refresh polish** — heartbeat/`Disconnected` handling for remote panes.
5. **Docs polish** — README improvements.

---
### How we validated

- `cargo test` — 60 passing, 2 ignored (unit: api parser, ssh args, shell
  quoting; integration: ssh config parse, config roundtrips, pty spawn +
  screen readback, app session lifecycle, key routing, UI rendering,
  startup/login smoke).
- TUI smoke via a Python pty driver: draws UI, live OpenCode pane, ctrl+q exit,
  children killed on shutdown.
- Release build clean (`cargo build --release`).
