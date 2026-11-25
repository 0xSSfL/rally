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

## Phase 39 — automatic provider failover, remembered across turns (feat/auto-failover)

**Done.** The request: when a model or account hits its token/rate/quota limit, rally must switch to
the next available one automatically — on **every** provider, not just `100milionseek` — and it must
keep checking provider/model status rather than rediscovering the same dead account on each turn.

Before, the router was reactive and turn-scoped: `Router` was created at the start of a turn
(`runner.rs`) and dropped at the end, so nothing survived. Turn two paid the same 429 as turn one.

- **New persistent registry** — `crates/rally-core/src/health.rs`: `State`, `Key` (provider, account
  label, model), `Record` (state, kind, `last_error`, `retry_at`, `failures`, `last_ok`) and
  `Health::{load, get, records, available, remaining_ms, next_change_ms, record_failure,
  record_success, prune, save, update, path, now_ms}`. Stored at `~/.local/state/rally/health.json`,
  written atomically (0600, temp + rename), merged with what is on disk under an exclusive `flock`
  so several sessions and even several processes can record at once without losing each other's
  knowledge. Entries are pruned once they are long past. Only availability problems are recorded —
  a content filter or a malformed request records nothing, so a bad request cannot poison a healthy
  account.
- **Policy router** — `crates/rally-core/src/router.rs`: `Policy` (`same_model_first` default,
  `free_first`, `cheapest`), wildcard `ChainEntry` (`provider/*`, `provider/*/*`), `Arena` (catalog +
  credentials + registry + clock) with `rank()` producing deduplicated candidates in tier order
  (chain → account rotation → policy), `preflight()` for "switch before spending a request",
  `on_failure_with()` for the reactive path, and `cooldown_for()` (base doubling per consecutive
  failure, capped; a provider's own `Retry-After` wins when sane, and is clamped so a hostile or
  bogus header cannot park an account for years or poison comparisons with NaN).
- **Runner wiring** — `crates/rally-core/src/runner.rs`: `preflight` runs before each step's request
  and reloads the context when it switches; both failure paths (`Outcome::Retry` and
  `StepError::Failed`) record into the registry *before* choosing the next candidate, so the switch
  sees the failure it is reacting to; the arena is fed from the location's cached catalog
  (`plugins.catalog`) rather than rebuilt per failure, with a fallback to the chain-only path when no
  catalog exists yet. `Router::current_account`/`set_account` keep the registry key consistent
  between the failure and the preflight check — a mismatch would make a cooldown invisible.
- **Config** — `crates/rally-config/src/cli/schema.rs`: `policy`, `rotate_accounts`, `cooldown_ms`,
  `max_cooldown_ms` added to the `router` block. Two hazards in that decoder shaped the design:
  it is whole-file all-or-nothing, so a key **missing** from the spec list is silently stripped,
  and a key **rejected** by a `Spec::Lit` drops the entire `cli.json` — keybinds, animations and
  all. `policy` is therefore a plain string that `router::Config::from_value` validates, and a typo
  is reported once as a transcript warning ("Provider router configuration problem: unknown router
  policy `cheapestt`…") while everything else in the file keeps working. A `Retry-After` from a
  provider is clamped to `max_cooldown_ms`, so a hostile or bogus header cannot park an account.
- **TUI** — `crates/rally-tui/src/app/health.rs`: `/health` panel listing every recorded model with a
  text state label plus colour, the remaining cooldown, a `N available · M cooling down` header, an
  empty state, and "unknown" for a remote location (never this machine's state by proxy).
- Docs: `docs/USAGE.md` "Provider router" rewritten (wildcards, policy, account rotation, cooldowns,
  the health registry, `/health`).

Files: `crates/rally-core/src/health.rs` (new), `crates/rally-core/src/router.rs`,
`crates/rally-core/src/runner.rs`, `crates/rally-core/src/lib.rs`,
`crates/rally-core/tests/failover.rs` (new), `crates/rally-config/src/cli/schema.rs`,
`crates/rally-config/tests/cli.rs`, `crates/rally-tui/src/app/health.rs` (new),
`crates/rally-tui/src/app/health_tests.rs` (new), `crates/rally-tui/src/app/{commands,input,mod}.rs`,
`crates/rally/tests/golden/wizard.json`, `docs/USAGE.md`, `AGENTS.md`, `PHASES.md`.

Tests run:
- `cargo test -p rally-config` — **210 passed**, 0 failed (156 unit + 19 CLI + 34 config + 1
  instruction fallback). `router_keeps_the_file_when_the_policy_is_unknown` replaces the old test that
  asserted the *whole* file was dropped on a typo'd policy — the behaviour that made a mistyped
  `policy` look like "all my settings stopped working".
- `cargo test -p rally-core --lib router::` — **24 passed**, 0 failed (adds
  `a_hostile_retry_after_cannot_park_an_account_forever` and
  `preflight_keeps_the_account_in_step_with_the_model_it_switched_to`).
- `cargo test -p rally-core --test failover` — **1 passed**, 0 failed. End to end against a mock
  OpenAI-compatible server: turn one 429s on the session's model, switches to the chain's fallback
  and finishes; the failure is in the registry with a live cooldown; a **new session's** turn then
  skips the cooling-down model entirely (it is never called) and runs on the fallback, and the
  fallback's own health stays clean while the original failure count is not reset by the switch.
- `cargo test --workspace --no-fail-fast` — **3287 passed, 5 failed, 213 suites**, and the 5 are
  entirely in the two pre-existing `rally-codemode` suites, each verified to fail identically on
  `main` at `43e2d86`:
  - `--test stdlib_number` — 2 failed. Last-digit differences in `Math.acosh`/`Math.atanh`
    (`1.3169578969248166` vs `…8`), i.e. the platform libm's rounding, not a rally change.
  - `--test upstream_replay` — 3 failed. Upstream Date-parity mismatches in the recorded TC39
    executions (`setters on an invalid Date answer NaN without overwriting a time set during
    coercion`).
  Everything the phase touches is green: `rally-core` 243 unit (+1 from the new router test) plus
  1 failover, `rally-config` 210, `rally-tui` 605, `rally` 113.
- One flake worth naming: `rally-codemode --test upstream_2_2 long_built_in_work_still_times_out`
  failed once under full parallel load and passed twice in isolation on both branches — a timing
  test, not a regression. It passed in the final run.

## Phase 40 — switching environments adopts the target machine's directory (feat/fleet-session-dir)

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

## Phase 41 — the rail is a live board: active chats, a model subline, a content-fitted width (feat/fleet-session-dir)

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

Tests: all in `crates/rally-tui/src/app/fleet_tests.rs` unless noted.
- Updated: `the_rail_shows_local_first_then_every_machine_and_the_picker_lists_them_all` (expects
  the `ChatMeta` rows, the 6 selectable rows), `the_picker_counts_the_same_chats_the_rail_shows`
  (`3 chats · 1 active`), `arrows_move_through_environments_and_chats_and_skip_headings`,
  `a_store_session_without_a_tab_is_listed_and_can_be_opened`,
  `after_switching_the_rail_*`, `the_wire_reply_parses_leniently` fixtures (idle sessions now
  carry `viewed`).
- New: `only_active_chats_are_on_the_rail`, `the_rail_never_shows_an_empty_agents_section`,
  `the_model_subline_is_under_the_title_and_never_selectable`,
  `the_rail_width_fits_the_content_and_is_clamped`,
  `a_remote_chat_is_unread_only_while_viewed_lags_idle`.

Tests run (`TMPDIR=/var/tmp/rally-tmp CARGO_TARGET_DIR=$HOME/.cache/rally-target`):
- `cargo test -p rally-tui --lib -- fleet` — **39 passed**, 0 failed.
- `cargo test -p rally-tui --lib` — **612 passed**, 1 failed, 5 ignored. The one failure,
  `app::perf::perf_frame_cost_independent_of_transcript_length` (a timing budget: 67 ms against
  40 ms), is a load-dependent flake in an unrelated benchmark-style test — it passes when run
  alone (`cargo test -p rally-tui --lib -- app::perf` — 2 passed, 5 ignored) and touches no code
  from this phase.
- `cargo test -p rally-connect --lib` — **68 passed**, 0 failed.
- `cargo check -p rally-tui --lib --tests` — no warnings from `fleet.rs`, `tabs.rs`, `app/mod.rs`
  or `fleet_tests.rs`.
- NOT committed/pushed — pending human validation.

## Phase 42 — the usage dashboard reports real cost and real hours (feat/fleet-session-dir)

**Done.** Three user reports about the usage dashboard (`ctrl+x u`), plus the bucketing they needed.

- **A row keeps its own cost and tokens under every metric.** `rows_of` used to collapse each
  breakdown line into one `f64`, chosen by the metric and printed in *both* numeric columns. A
  Tokens-mode table therefore printed a token count under `$` and a cost under `tokens` — whichever
  was not the sort key was simply the other field of a tuple built for one. It now returns
  `Vec<Row>` (`key`, `label`, `cost`, `tokens`); `Row::value(metric)` is only the sort/share basis,
  so the table always prints the row's real cost and its real token count.
- **"Past 24h" is bucketed per hour.** `rally-core`'s `provider_usage` gained `hourly()`, next to
  `daily()`: one bucket per local wall-clock hour, keyed `YYYY-MM-DD HH:00`, with empty hours
  present so the axis stays continuous, and a DST day holding 23 or 25 buckets rather than a gap.
  The summing loop both share moved into `fill()`, so sessions are counted the same way in both.
  `UsageView` carries an `hourly: bool` and `x_label()` ticks a day label as `11-22` and an hour
  label as `14:00`.
- **The chart reads as bars.** It was an area chart that filled every column, so two buckets looked
  like one wall. Each bucket now gets an equal column slot, a slot with room for a gutter centres a
  bar capped at `MAX_BAR = 4` columns, and a bar is a `█` body under a `▀` cap so its height is
  what the eye reads. More buckets than half the width still falls back to one column per sample.

Files: `crates/rally-tui/src/ui/usage_view.rs` (`Row`, `rows_of`, `x_label`, `hourly`),
`crates/rally-tui/src/ui/chart.rs` (`MAX_BAR`, `grid`), `crates/rally-tui/src/app/usage.rs`,
`crates/rally-core/src/provider_usage.rs` (`hourly`, `fill`),
`crates/rally-tui/src/app/usage_tests.rs`.

Tests added:
- `ui::usage_view::tests::a_breakdown_row_keeps_its_own_cost_and_tokens_under_every_metric` — the
  Tokens view still prints the row's own `$` figure and the Cost view still prints its tokens.
- `ui::usage_view::tests::an_hourly_series_renders_clock_ticks_and_hourly_day_rows` — an hourly
  series ticks `14:00`, and its day rows carry the hour label.
- `app::usage_tests::the_breakdown_cost_column_shows_cost_in_tokens_mode`,
  `app::usage_tests::the_24h_range_is_bucketed_per_hour_and_longer_ranges_per_day`,
  `app::usage_tests::an_unpriced_model_makes_the_cache_saving_unknown_not_zero`,
  `app::usage_tests::the_usage_price_table_never_invents_a_cache_price`.
- `rally-core` `provider_usage`:
  `hourly_buckets_cover_each_hour_contiguously_and_label_the_clock`,
  `hourly_buckets_use_the_local_clock_in_a_non_utc_timezone`,
  `filter_provider_rebuckets_an_hourly_series_too`.
- `chart.rs` helpers `ink`, `bottom_runs` and `height` assert the bar shape and the gutter, and a
  bar is never wider than `MAX_BAR`.

Tests run: `cargo test -p rally-tui --lib -- usage` — **37 passed**, 0 failed.
- NOT committed/pushed — pending human validation.

## Phase 43 — importing a chat works on every environment, over the relay (feat/fleet-session-dir)

**Done.** `ctrl+x i` opened the import picker against the server the TUI is *connected to*, so after
a switch it had nothing to offer, and a peer without the feature answered `404` with no
explanation.

- **The import API is a real route pair.** `rally-server`'s `rally_api` registers the import
  endpoints (the source list, and one import) next to the spec routes, and `rally-backend`'s new
  `rally_import` adapts the live app to them. The wire shape is camelCase like every other rally
  API; a source that cannot run keeps the reason it cannot.
- **A registered importer answers the wire shape; an unregistered one answers `501`.** A peer old
  enough to have no importer answers `501` rather than `404`, so the picker can say "that machine
  is too old" instead of "nothing to import".
- **The picker follows the switch.** `app/import.rs` asks the *current* client, so opening it after
  a switch lists that machine's sources; `on_this_machine` gates the paths it advertises, so an
  attachment path is only offered where it exists.
- **Relay transport.** `rally-connect`'s `chat.http` op carries a stream: `stream_id` names the
  stream, `cursor` says how many bytes the requester already has, and `close` releases the upstream
  connection when the client goes away. Every field after `stream` is additive and defaulted, so an
  older peer parses the frame and gets the old single-batch answer.

Files: `crates/rally-server/src/rally_api.rs`, `crates/rally-server/src/app.rs`,
`crates/rally-server/src/router.rs`, `crates/rally-server/src/server.rs`,
`crates/rally-backend/src/rally_import.rs`, `crates/rally-backend/src/lib.rs`,
`crates/rally-tui/src/app/import.rs`, `crates/rally-tui/src/api/mod.rs`,
`crates/rally-tui/src/api/types.rs`, `crates/rally-connect/src/chat.rs`.

Tests added:
- `rally-server/tests/rally_api.rs`: `unregistered_import_endpoints_answer_501_not_404`,
  `import_endpoints_require_auth`, `a_registered_importer_answers_the_camel_case_wire_shape`,
  `an_import_failure_carries_the_implementation_reason`,
  `the_extras_do_not_disturb_the_spec_routes`.
- `rally-backend/src/rally_import.rs`: `a_source_maps_to_every_wire_field`,
  `an_unavailable_source_keeps_its_reason`, `an_outcome_maps_to_every_wire_field`,
  `the_wire_shape_is_camel_case`.
- `rally-tui/src/app/import_tests.rs`: `the_picker_opens_on_a_remote_environment`,
  `a_404_or_501_means_the_peer_is_too_old`, `an_old_peer_explains_itself_instead_of_an_empty_list`,
  `a_real_failure_closes_the_picker_and_reports_the_error`,
  `every_source_is_a_row_and_the_counts_match_what_the_import_delivers`,
  `the_summary_counts_imported_and_already_present_rows`,
  `a_finished_import_reports_and_an_empty_one_does_not`,
  `on_this_machine_is_false_after_a_switch`,
  `a_pasted_attachment_advertises_its_path_only_on_this_machine`.
- NOT committed/pushed — pending human validation.

## Phase 44 — an image cap stops a session wedging itself on screenshots (feat/fleet-session-dir)

**Done.** A session replays its whole history every turn. An endpoint that enforces a hard
per-request image limit therefore answers `400 too_many_images` ("At most 8 images per request") on
*every* turn once the transcript holds more screenshots than it allows — the session is wedged
forever, because the next turn resends exactly the same images.

- `rally-ai`'s new `images.rs` bounds the images one request carries: the oldest are replaced with
  `[image omitted: <file>]` (named, so the model knows what it lost and can read it again) and the
  newest are kept. `DEFAULT_MAX_IMAGES = 8` is the strictest limit seen in the wild, applied when a
  model declares nothing, so a model that says nothing still cannot wedge.
- `Compatibility::max_images` (`maxImages` on the wire) lets a model — or its provider, which its
  models inherit — raise the cap; `0` elides every image. `compile.rs` reads it once per request
  rather than per message.
- Documented where the other per-model knobs live (`docs/USAGE.md`, "One compatibility knob rally
  adds: `maxImages`", including the wedge-forever rationale and the `/compact` escape) and listed
  as a deliberate difference from upstream in `docs/COMPATIBILITY.md`.

Files: `crates/rally-ai/src/images.rs` (new), `crates/rally-ai/src/compile.rs`,
`crates/rally-ai/src/types.rs`, `crates/rally-ai/src/media.rs`, `crates/rally-ai/src/lib.rs`,
`crates/rally-config/src/schema.rs`, `docs/USAGE.md`, `docs/COMPATIBILITY.md`.

Tests: 9 in `crates/rally-ai/src/images.rs` — `under_the_cap_is_unchanged`,
`over_the_cap_keeps_the_newest_and_names_the_oldest`, `zero_images_is_a_no_op`,
`a_mixed_message_keeps_its_text`, `count_never_exceeds_the_cap`,
`tool_result_images_are_counted_and_stubbed_in_place`,
`a_stub_falls_back_to_the_media_type_without_a_filename`, `non_image_media_is_left_alone`,
`zero_cap_elides_every_image`.
- NOT committed/pushed — pending human validation.

## Phase 45 — the relay streams an SSE answer instead of buffering it (feat/fleet-session-dir)

**Done.** A relayed `chat.http` request with `stream: true` was cut short and buffered: the
answering machine collected the whole SSE answer and sent it as one batch, so a long generation
arrived only at the end and a live one could not be watched at all.

- `rally-connect`'s `http.rs` keeps a per-stream buffer keyed by `(requester, stream_id)`, so two
  clients never share a cursor. `take_chunk` hands back only the bytes after the requester's
  `cursor`; an ended stream answers `done` with no more bytes; a cursor from a stream that has
  already been swept is served from the buffer start instead of replaying the whole answer.
- One answer never exceeds the frame budget, so a large chunk cannot make one frame enormous.
- `close` releases the upstream connection: a client that goes away would otherwise leave the
  session lingering until it idled out. `sweep_streams` reclaims a stream nobody has read for
  `STREAM_IDLE` and closes its upstream.
- `close()` now sets the flag with `watch::Sender::send_replace`: `send` is a no-op when the sole
  receiver has dropped, so a closed stream never reported itself closed.
- Everything is additive on the wire: an older peer sees the same frame it always did.

Files: `crates/rally-connect/src/http.rs` (`StreamState`, `take_chunk`, `answer_stream`,
`close_stream`, `sweep_streams`, the `STREAM_*`/`MAX_*` constants),
`crates/rally-connect/src/chat.rs` (`ChatOp::Http`'s `stream_id`/`cursor`/`close`, `answer_as`),
`crates/rally-connect/Cargo.toml`, `crates/rally-tui/src/api/mod.rs`.

Tests: 9 in `crates/rally-connect/src/http.rs` —
`take_chunk_hands_back_what_the_cursor_has_not_seen`,
`an_ended_stream_answers_done_with_no_more_bytes`,
`a_stale_cursor_is_served_from_the_buffer_start_instead_of_replaying`,
`one_slice_never_exceeds_the_frame_budget`,
`an_idle_stream_is_swept_and_its_upstream_connection_closed`,
`closing_an_unknown_stream_is_harmless`, `a_closed_stream_reports_it_instead_of_hanging`,
`a_streamed_body_arrives_whole_and_in_order_across_chunk_boundaries` (a real axum SSE endpoint,
end-to-end through `answer_stream`),
`a_plain_reply_stays_wire_compatible_with_peers_that_cannot_stream`.
- `cargo test -p rally-connect --lib` — **73 passed**, 0 failed.
- NOT committed/pushed — pending human validation.

## Phase 46 — each environment remembers its own workspace, and `alt+N` jumps to its chats (feat/fleet-session-dir)

**Done.** Two reports, in this order because the second builds on the first.

- **Per-environment workspace.** Switching environments called `clear_switched_state()`, which
  wiped the tabs, the open chat, the scroll positions and the drafts — correct in that none of it
  belongs to the new server, but it meant switching back landed on an empty Home and lost an unsent
  draft. `Fleet` now keeps `workspaces: HashMap<String, Workspace>`, keyed by the environment name
  `apply_switch` stores in `fleet.env` (`workspace_key`). `Workspace` holds `tabs`, `closed_tabs`,
  `open`, `scroll` and `drafts`. `save_workspace()` runs before the label moves and also copies
  `editor.info()` into `drafts`, because `navigate` is the only thing that normally does that, so a
  draft typed and never sent would otherwise be the one thing a switch loses. `restore_workspace()`
  runs after the wipe. A workspace equal to `Workspace::default()` is removed rather than stored, so
  a machine visited once keeps no blank entry. This is in memory only — nothing is written to disk.
- **A stale id is never routed.** The post-switch session list is fetched asynchronously, so at
  restore time the new server's store is empty. The open chat is therefore only *remembered* in
  `Fleet::restore_open` and entered by `adopt_switched_sessions` once the ids can be checked against
  that server's store; a tab, view or draft whose id the server no longer has is dropped. A
  snapshot is only ever restored for the environment it was saved from.
- **`alt+1…9` jumps to the Nth active chat on any machine.** `fleet_jump(n)` numbers the rail's
  chat rows in draw order — exactly what a reader counts looking at the rail — and opens that chat.
  A local chat opens as a session; a remote one runs `apply_switch` and enters the chat once its
  machine's list arrives (through `restore_open`). Anything it cannot do is a toast, never a silent
  no-op and never a route to another server's id: no fleet source, a number past the list,
  `tabs.fleet` off, or a remote machine with no switch path.
- **`alt+N`, not `ctrl+N`.** `ctrl+1…9` are already `session.tab.select.N`, and the rail needs tabs
  on, so a second `ctrl+N` family would shadow the tabs in the only configuration that can show the
  rail. `alt+N` is free. The nine ids are synthesized in `input.rs` like the tab-select family, so
  they need no registry of their own.
- `keymap::DEFINITIONS` grew by nine to **259**; both count guards
  (`keymap::tests::matching`, `app::prefix_tests::the_count_guard_matches_the_table`) were updated
  to the real number and `is_dispatchable` learned `fleet.jump.`.

Files: `crates/rally-tui/src/app/fleet.rs` (`Workspace`, `Fleet::workspaces`,
`Fleet::restore_open`, `workspace_key`, `App::save_workspace`, `App::restore_workspace`,
`App::current_env_key`, `App::fleet_jump`, `apply_switch`, `adopt_switched_sessions`),
`crates/rally-tui/src/app/commands.rs` (`fleet.jump.N` dispatch),
`crates/rally-tui/src/app/input.rs` (synthesized ids), `crates/rally-tui/src/keymap/defs.rs`,
`crates/rally-tui/src/keymap/mod.rs`, `crates/rally-tui/src/app/prefix_tests.rs`,
`crates/rally-tui/src/app/fleet_tests.rs`, `docs/KEYMAP.md`.

Tests added, all in `crates/rally-tui/src/app/fleet_tests.rs`:
- Workspace: `switching_away_and_back_restores_tabs_the_open_chat_scroll_and_drafts`,
  `two_environments_keep_separate_workspaces`,
  `a_restored_tab_that_no_longer_exists_on_the_server_is_dropped`,
  `the_open_chat_is_only_entered_once_the_server_confirms_it`,
  `an_empty_workspace_is_not_remembered`, `a_draft_typed_but_never_sent_survives_a_switch`.
- Jumps: `alt_n_jumps_to_the_nth_active_chat_across_machines`,
  `alt_n_past_the_list_is_a_toast_not_a_crash`, `alt_n_says_so_when_the_fleet_rail_is_off`,
  `alt_n_to_an_unreachable_machine_says_so_and_does_not_switch`,
  `the_jump_keys_are_alt_digits_so_they_never_shadow_local_tabs`.
- `the_rail_gate_is_exactly_sidebar_plus_content_width`, which pins the documented 74-column gate
  to the two constants `fleet_rail()` adds up, so changing either fails a test rather than making
  `docs/ENVIRONMENTS.md` quietly wrong.

Tests run (`TMPDIR=/var/tmp/rally-tmp CARGO_TARGET_DIR=$HOME/.cache/rally-target-fleet`):
- `cargo test -p rally-tui --lib -- fleet` — **51 passed**, 0 failed.
- `cargo test -p rally-tui --lib` — **633 passed**, 0 failed, 5 ignored.
- NOT committed/pushed — pending human validation.

## Phase 47 — failover is on by default, and findable in Settings (feat/router-default)

**Done.** Phase 39 shipped the router but made it strictly opt-in: `Config::default()` had
`enabled: false` and `is_active()` demanded a written `chain`, `rotate_accounts` or `policy`. The
report was "I can't find it in Settings", and the deeper problem was that a working setup needed a
hand-written `cli.json` block that nothing in the UI mentioned. Both are fixed.

- **On by default.** `Config::default()` is now `enabled: true` with `DEFAULT_ON` (all five
  availability reasons), and `is_active()` is just `enabled && !on.is_empty()` — the "has
  candidates" clause is gone, because the policy tier ranks the catalog and therefore always has
  somewhere to go. `enabled: false` and `on: []` remain the explicit opt-outs; an absent `router`
  block, an empty `router` object and a malformed one all decode to the active default.
- **The guard that makes this safe.** With the router always on, a session whose catalog offers one
  model would have reached `on_failure_with` with nothing untried and returned `Switch::Exhausted`,
  rewriting every ordinary error as `"… (provider router tried all 0 fallback entries for
  rate_limit)"`. `on_failure_with` now returns `Switch::No` unless `tried.len() > 1` — that length
  is exactly "at least one candidate was walked", since `set_model` seeds `tried` with the user's
  own model. This mirrors the `walked` flag `Router::on_failure` already used for the no-catalog
  path. An always-on default would otherwise have made errors strictly worse for anyone with
  nothing to fail over to.
- **Settings rows.** `/settings` gained a `Router` group: **Automatic failover**
  (`router.enabled`), **Switch order** (`router.policy`, the three `Policy` values) and **Rotate
  accounts** (`router.rotate_accounts`). All three drive the existing generic `values` stepper, so
  `change_setting` needed no new arm, and `edit_config_text` creates the missing `router` object
  (`insert_nested_path_creation` / `set_nested` already pinned that), so changing a row on a machine
  with no `router` block writes `{"router": {"enabled": false}}` rather than failing. `cooldown_ms`,
  `max_cooldown_ms`, `chain` and `on` were left in `cli.json`: a left/right stepper has no sensible
  semantics for lists, and the two ms rows would have needed their own stepping arms plus footer
  formatting to avoid printing a raw `60000`.
- **Docs.** `docs/USAGE.md` "Provider router" now opens with the on-by-default truth and leads with
  how to turn it *off*. It gains a "Many providers, one key each" subsection for the shape that
  prompted this (several single-key providers serving the same model: `policy` handles it, a chain
  is not required, and `rotate_accounts` does **not** help because it rotates labels within one
  provider). It also documents the new guard, and states honestly that a model with no cost entry
  counts as free in `free_first` and as `0` in `cheapest`, so a chain is the way to pin an order.

- **`runs_do_not_stop_early` needed a router opt-out.** The always-on default broke
  `crates/rally-core/tests/stops.rs`, and the failure was real, not flaky: it runs three cases on one
  `App` sharing one `XDG_STATE_HOME`, case 2 returns a deliberate `429 Retry-After: 60`, and the
  router recorded that cooldown globally (as designed). Case 3 then fails over *before* its first
  request. The policy tier ranks the whole `models.dev` catalog, not only the one `mock/m1` this
  project declares, so it switched to a real `opencode/*` free model — proven by instrumenting
  `preflight` and reading the ranked list, then restoring the file byte-for-byte — and the mock never
  served case 3's first request. That test covers tool panics, interrupts and permission asks, not
  failover, so it now writes `{"router": {"enabled": false}}` with a comment explaining why, and its
  assertions are untouched.

Files: `crates/rally-core/src/router.rs` (`DEFAULT_ENABLED`, `DEFAULT_ON`, `Config::default`,
`from_value`, `is_active`, `on_failure_with`; the now-unused `Config::policy_set` field removed —
`is_active` was its only reader and `Debug`/`Clone` the only user), `crates/rally-core/tests/stops.rs`
(router opt-out only), `crates/rally-tui/src/app/commands.rs` (`settings`), `docs/USAGE.md`, `PHASES.md`.

Tests run (`TMPDIR=/var/tmp/rally-tmp CARGO_TARGET_DIR=$HOME/.cache/rally-target-ws`):
- `cargo test -p rally-core --lib router::` — **26 passed**, 0 failed. `config_is_opt_in` became
  `config_is_on_by_default_but_can_be_disabled` (asserts the active default, both opt-outs, and that
  an empty `router` object is not an opt-out); new
  `an_active_router_with_nothing_to_try_keeps_the_original_error` pins the guard — one-model
  catalog → `Switch::No`, and a second failure after a real switch → `Switch::Exhausted`, with the
  same failure twice still reporting once.
- `cargo test -p rally-core --test stops` — **1 passed**. `cargo test -p rally-core --test failover`
  — **1 passed** (real failover still switches).
- `cargo test -p rally-tui` — **642 passed**, 0 failed, 5 ignored.
- `cargo test --workspace --no-fail-fast` (final source, after the `policy_set` removal) — 213 suites,
  **3347 passed, 11 failed, 14 ignored**. Every failure was checked, and none is from this change:
  - **5 known pre-existing** `rally-codemode`: `--test stdlib_number` (`Math.acosh`/`Math.atanh` last
    digit — platform libm rounding) and `--test upstream_replay` (Date parity in the recorded TC39
    executions).
  - **`rally-core --test permission_always`** — `always_reply_saves_rule_for_session_project` fails in
    isolation on this branch *and* on clean `main` (`b75de7e`), 3/3 runs, same `Err(per_request_id)`
    from `Permissions::reply`'s `pending.shift_remove`. Pre-existing, unrelated to the router.
  - **`rally-core --test local_providers`** — 4 `lmstudio_*` "condition not reached in time" under
    parallel load; **20 passed** when rerun alone. Timing.
  - **`rally-tui --lib perf_frame_cost_independent_of_transcript_length`** — 83.09 ms against a 40 ms
    budget under load; **passes alone** with `perf_flood_keys_responsive`.
  - **`rally --test e2e run_stopped_by_a_signal_cancels_and_exits_at_once`** — a 1.9 s shutdown budget;
    **passes alone**.
- NOT committed/pushed — pending human validation.

## Phase 48 — the rail is live-only, the stream follows a switch, notifications arrive (fix/fleet-live)

**Done.** Four defects found while using the fleet for real work, ported onto `main` by hand
(`main` and `feat/fleet-session-dir` are siblings from `43e2d86`, so this carries only the fixes,
not the fork content `main` already represents differently).

- **The rail is live-only.** `FleetChat::is_active` no longer takes `open_local`: a chat is on the
  rail while a turn runs (`status.busy`), something waits on the user (`status.attention`), or it
  finished unread (`status.unread`). The old "open in a tab here" clause pinned every chat with a
  tab to the rail forever — the rail was a tab list that never self-cleaned. `unread` is
  `idle > viewed`, so it clears the moment the chat is opened: a finished chat removes itself with
  no special case, and one that finished while the user was away still shows once. Everything
  parked stays reachable through `ctrl+x l`. The signature narrowed with the rule
  (`is_active(&self)`), and the three call sites (the rail, the picker's active count, the remote
  count) were updated. An open tab is explicitly not a reason any more.
- **The empty rail explains itself.** When no machine has a chat, the `agents` heading stays and
  carries one muted `FleetRow::Hint` — `nothing running · ctrl+x l for all chats` — under the
  environments, which stay one row per machine so every machine is still a switch target.
  `FleetRow::Hint(&'static str)` is drawn at the chat-title indent and is never selectable:
  `selectable_rows` names only `Machine`/`Chat`, and every exhaustive `match` on `FleetRow`
  (draw, content width, `fleet_switch`) gained the arm. `sync_fleet_selection` also clamps
  `selected` to the last selectable row, because the rail can shrink under the cursor when a chat
  finishes and is read.
- **A tab's spinner survives an environment switch.** `tab_status` trusted only the in-memory
  `Store::active` map, which `clear_switched_state` empties, so a genuinely running tab in the
  environment we just entered drew the idle dot. One shared predicate, `tabs::is_turn_running`
  (`time.busy > time.idle`), is now the third source of "busy" — OR'd with the live map and
  non-synthetic pending work — for both `tab_status` and the rail's `local_chat`.
- **The event stream follows a switch.** `Client` carries a `tokio::sync::watch::Sender<u64>`
  generation, bumped in `set_endpoint` after the `conn` write guard is dropped (no lock across the
  send). `connect` subscribes *before* the handshake and `select!`s three arms — generation change,
  the idle watchdog, and `stream.next()` — returning the new `Outcome::EndpointChanged` distinct
  from `Ended`. `run` handles it with no backoff, no error status and `attempt = 0`, so a
  deliberate move never flickers the status line into "broken". Without this the socket stayed
  attached to the environment we left and a busy server never tripped the watchdog: no live
  transcript, and the old environment's events applied to the new store. The local-service
  reconnect hook now runs only while the generation still matches the one it resolved for, and a
  resolution that raced a switch is discarded instead of dragging the client back home. The idle
  timeout is factored into `run_with_idle` so tests use a short one; `IDLE_TIMEOUT` stays 45 s.
- **Notifications arrive.** Delivery was OSC 777/9 only, which `st` drops silently, and
  `should_raise` suppressed everything while the window had focus. `desktop()` now spawns
  `notify-send -a rally -u <urgency> <title> <message>` (`critical` for `kind == "error"`, else
  `normal`) and returns whether one launched; OSC is the fallback only when it did not. Guards run
  cheapest-first: `cfg!(test)`, then the `RALLY_NO_DESKTOP_NOTIFY` opt-out (non-empty value, read
  through the pure `is_opt_out_value(Option<&OsStr>)` so it is testable without touching process
  env), then `cfg!(target_os = "macos")`. `is_notification_delivery_suppressed` combines the test
  and env guards because the OSC fallback writes raw fd 1, which libtest does not capture.
  `should_raise(focused, viewing, child, enabled)` is silent only when focused *and* viewing the
  session that just finished; `notify` computes `viewing = session == app.session_id()` from the
  new `session` argument, so a focused window showing another chat still notifies.
- **rust-skills audit.** `mini/marked.rs` hoists five per-cell `Regex::new` into `Lazy` statics
  (`TABLE_ALIGN_EDGES`, `TABLE_ROW_TRAILING_NEWLINE`, `TABLE_ALIGN_RIGHT`, `TABLE_ALIGN_CENTER`,
  `TABLE_ALIGN_LEFT`); `rally-ai`'s `merge_records` loses its dead `defined.len() == 1` branch (two
  identical arms that returned `Some({})` for an empty record where the doc promises `None`);
  `rally-connect` shares one `OnceLock<reqwest::Client>` between `post` and `get`; and the relay
  reply loop fetches `multi::all_devices` once before polling instead of once per ~300 ms tick — a
  hard `?` failure, because no frame can be verified without the relay's keys, with the security
  comment kept (keys come from the device list, never from `frame.from`).

Files: `crates/rally-tui/src/attention.rs` (desktop transport, guards, `should_raise`/`notify`
signatures, tests), `crates/rally-tui/src/app/mod.rs` (four notify call sites pass
`ev.session_id()`), `crates/rally-tui/src/api/mod.rs` (`generation`, `generation_rx`, `set_endpoint`
bump), `crates/rally-tui/src/api/sse.rs` (`Outcome::EndpointChanged`, generation arm,
`run_with_idle`, hook generation gate, tests), `crates/rally-tui/src/app/tabs.rs` (`is_turn_running`,
`is_session_busy`, `tab_status`), `crates/rally-tui/src/app/fleet.rs` (live-only `is_active`,
`FleetRow::Hint`, empty-rail hint, `sync_fleet_selection` clamp, remote alert passes `None`),
`crates/rally-tui/src/app/fleet_tests.rs`, `crates/rally-tui/src/mini/marked.rs`,
`crates/rally-ai/src/json.rs`, `crates/rally-connect/src/client.rs`, `crates/rally-connect/src/chat.rs`,
`PHASES.md`.

Deliberately not ported: `crates/rally-connect/src/http.rs` (`main`'s Phase 45 streaming is newer
and independent), `rally-ai`'s `compile.rs`/`images.rs`, `rally-backend`'s `rally_import.rs`,
`rally-server`/`rally-config`/`serve.rs`/`import.rs` (fork content already represented differently
on `main`), any `ctrl+N` binding (`main` uses `alt+N` because `ctrl+1…9` select local tabs), and the
`docs/COMPATIBILITY.md` / `docs/ENVIRONMENTS.md` fork text.

Tests run (`TMPDIR=/var/tmp/rally-tmp CARGO_TARGET_DIR=$HOME/.cache/rally-target`):
- `cargo test -p rally-tui` — **661 passed, 0 failed, 5 ignored**. The two switch-time tests
  (`a_turn_that_is_running_after_a_switch_keeps_its_spinner_from_the_persisted_pair`,
  `a_finished_turn_is_not_busy_from_the_persisted_pair_after_a_switch`) were added during review to
  cover `tab_status`'s new third source of "busy"; the first was proved to fail with the
  `is_turn_running` disjunct removed and `tabs.rs` restored byte-for-byte afterwards.
- `cargo test -p rally-connect` — **73 passed, 0 failed, 1 ignored**.
- `cargo test -p rally-ai` — **602 passed, 0 failed**.
- `cargo test --workspace --no-fail-fast` — **3374 passed, 5 failed, 14 ignored**. The five are the
  pre-existing `rally-codemode` golden failures this branch did not touch: `math`,
  `sampled_formatting_and_math`, `upstream_2_3_0_executions_replay`,
  `upstream_2_3_1_executions_replay`, `upstream_executions_replay_exactly`. (`main` also carries
  `cli::wizard::tests::upstream_transcripts`; it passes here.)
- NOT committed/pushed — pending human validation.
## Phase 49 — a finished agent notifies, and an unconfigured kind plays a real sound (fix/notify-finish)

**Done.** Three reports, all real, all in `crates/rally-tui/src/attention.rs`.

- **A notification was suppressed whenever the window had focus.** `should_raise` was
  `enabled && !child && focused != Some(true)` — so a focused terminal silenced *every* alert, even
  one for a chat the user was not looking at. This is why "the agent finished" never announced
  itself: the TUI was running in a focused window the whole time. `notify()` now takes a `session`
  parameter and compares it with `app.session_id()`, so the rule can distinguish "focused, looking
  at something else" from "focused, already looking at this chat"; the five call sites
  (`permission`, `question`, `done`/`subagent_done`, `error` and the fleet's remote alert) pass it.
  `None` means "cannot tell", which notifies.
- **The popup and the sound consulted different gates**, which is what the second report —
  "I hear the sound but see no popup" — actually was. The popup was gated on `deliver` (suppression
  **and** `should_raise`), while the sound branch re-read the suppression predicate alone and never
  asked `should_raise`. With focus reporting on and the finished chat on screen, `should_raise` was
  false and the popup was correctly withheld — but the sound, which had not been asked, played
  anyway. Two functions answered one question, so they could disagree.
- **Now one decision drives both channels.** `notify()` checks suppression once and returns early,
  then calls one pure seam, `decide(focused, viewing, child, notifications, sound, viewing_alerts)`,
  which computes `attention_on = notifications || sound`, asks `should_raise` once, and turns the
  answer into the two channels with `deliver` (`popup: raise && notifications`,
  `sound: raise && sound`). The popup and the sound both read that one result, so no path can make
  them disagree. `should_raise` is
  `attention_on && !child && (viewing_alerts || !(focused == Some(true) && viewing))` and stays a
  pure function, unit-tested directly. A subagent session is silent on both channels.
- **The two settings stay independent.** `should_raise`'s `enabled` parameter is
  `notifications || sound` — "any channel is on" — **not** `notifications`. Folding `notifications`
  in there made `{"notifications": false, "sound": true}` silence everything, since `deliver` also
  applies each flag per channel; that regression was caught in review and is now pinned by
  `sound_only_configuration_still_plays_with_notifications_off`. Only turning *both* off disables
  the feature, and `docs/USAGE.md` says so.
- **`attention.viewing` decides the focused-and-viewing case**, default `"notify"`: the user asked
  twice to be told when an agent finishes, so sitting in that chat is not a reason to withhold it.
  `attention.viewing: "silent"` restores the old rule (a focused window already showing the finished
  chat stays quiet), and only that one case changes — an unfocused or unknown-focus window notifies
  either way.
- **`attention.sound: true` was inaudible.** With no `attention.sounds.<kind>` configured, the sound
  branch wrote a bare `BEL` byte. `BEL` is a compile-time terminal option and dwm's `st` ships
  `bellvolume = 0`, so the byte was swallowed: the desktop popup arrived, nothing was heard. A new
  `default_sound(kind)` resolves an unconfigured kind to the desktop's own theme
  (`done` → `complete.oga`, `error` → `dialog-error.oga`, `question`/`permission` → `message.oga`,
  `bell.oga` last) and only returns a path that exists, so a machine without the theme still reaches
  the bell. `play()` now reports whether a player started, and the bell is used only when it did
  not. Config still wins: an explicit `attention.sounds.*` is tried first, unchanged.
- **Suppression covers sound too.** `RALLY_NO_DESKTOP_NOTIFY` (and `cfg!(test)`) previously stopped
  the popup and the OSC fallback but not the sound, so a test harness driving the production event
  path could play an alert per fixture. Both the file path and the bell are now gated on the same
  predicate.

Files changed:

- `crates/rally-tui/src/attention.rs` — the unified gate (`decide`, `deliver`, the single raise
  value, the early suppression return), the `should_raise` rule taking `attention_on` and
  `viewing_alerts`, the `session` parameter, `default_sound`, and `play` returning `bool`; new tests
  `a_finished_chat_notifies_even_while_viewing_by_default`,
  `viewing_can_be_configured_to_stay_silent`, `the_popup_and_the_sound_share_one_decision` (sweeping
  all four channel combinations), `sound_only_configuration_still_plays_with_notifications_off`,
  `a_disabled_channel_does_not_enable_the_other`,
  `an_unconfigured_kind_resolves_to_a_real_sound_file_when_the_theme_exists`,
  `an_error_uses_a_different_sound_from_a_completion`, and the focus-rule tests
  (`a_focused_window_still_notifies_for_another_chat`,
  `a_focused_window_showing_the_finished_chat_stays_silent`,
  `an_unfocused_window_notifies_even_while_viewing`, `unknown_focus_notifies_even_while_viewing`).
  `disabled_notifications_never_raise` became `no_channel_enabled_never_raises`, since `enabled`
  now means "any channel on".
- `crates/rally-tui/src/config.rs` — `Config::viewing_alerts()` beside `notifications()` /
  `sound()` / `remote_notifications()`, plus the `viewing_alerts_default_to_on_and_honour_silent`
  test.
- `crates/rally-tui/src/app/mod.rs` — four call sites pass `ev.session_id()`.
- `crates/rally-tui/src/app/fleet.rs` — the remote alert passes `None` (a remote chat is never the
  session on screen), so an agent finishing on another machine notifies while you are focused on a
  local one.
- `docs/USAGE.md` — the `attention.viewing` key in the JSON block and the table, the corrected
  paragraph about focus (notifications are no longer suppressed while focused), the sentence stating
  the popup and the sound are one decision, and the sound-theme fallback with why the bell alone is
  not a reliable default.

Tests run:

- `cargo test -p rally-tui --lib` — **656 passed**, 0 failed, 5 ignored.
- `cargo test --workspace --no-fail-fast` — see the "Full workspace suite" line below.
- `cargo check --workspace --all-targets` — clean.
- Audio verified by hand: `paplay` plays `complete.oga`, `dialog-error.oga` and `message.oga`.
- End-to-end, by the human: an agent finishing on the `scraping` environment played the sound **and**
  raised the desktop popup on the laptop — cross-machine, which is the connect feature working.

Note: `wt/notify-fix` is branched from `5bad8d8` and carries only this fix. The rest of `e767c5c`
(live-only rail, SSE-follows-a-switch, the `rust-skills` audit) was deliberately left out — it
conflicts with `main` and is being ported separately.
## Phase 50 — `alt+↑` selects the transcript, not the left rail (fix/selection-bounds)

**Done.** One report: pressing `alt+↑` to select the previous message highlighted and copied the
left rail along with the transcript.

- **The row rule was written for a mouse drag, then reused for navigation.** `Selection::contains`
  and `Selection::text` computed a middle row's columns as `from = 0, to = u16::MAX` — "everything on
  this row". That is right for a drag, where the pointer defines the edges, and wrong for a
  navigation selection, which spans a message and so always has middle rows. Those rows reached
  column 0, across the fleet rail: the highlight painted it, and `y` copied its session titles.
- **A selection now carries the region it may touch.** `Selection::bounds: Option<Rect>` is "the only
  region this selection may paint or extract text from", and the row→column rule moved into one
  private `Selection::columns(y)` so `contains` and `text` cannot disagree:
  - a row outside `anchor..=focus` yields nothing;
  - middle rows still default to `0 .. u16::MAX` (mouse edge-to-edge preserved);
  - with non-empty `bounds`, rows outside `bounds.y..bounds.bottom()` yield nothing and the columns
    are clamped to `bounds.x .. bounds.right()-1`;
  - an empty rect is ignored rather than treated as a 0×0 cage, so a caller that sets
    `bounds: Some(Rect::default())` before the first draw selects normally instead of selecting
    nothing.
  `contains` and `text` are now thin wrappers over `columns`, and `text` also clamps to the buffer's
  own area. A row outside the bounds contributes an empty line, so the row count and alignment are
  unchanged.
- **Only navigation is bounded.** `select_navigated_message` sets
  `bounds: (!r.is_empty()).then_some(r)` from `transcript_rect`; `selection_down` (and the copy-mode
  constructions) keep `bounds: None`, so a mouse drag is byte-identical to before — `columns`
  reduces to the old expression.

Files changed:

- `crates/rally-tui/src/app/selection.rs` — the `bounds` field, `columns()`, `contains`/`text` over
  it, and 4 tests: `a_nav_selection_never_paints_the_left_rail`,
  `a_nav_selection_copies_only_the_transcript`,
  `pressing_alt_up_selects_only_the_transcript_and_never_the_rail`, and
  `a_mouse_drag_still_selects_a_middle_row_edge_to_edge`.
  The third is the one that matters: it drives the **real `alt+up` stroke through `App::on_key`**,
  asserting the stroke resolves to `session.message.previous` and then checking the drawn buffer, so
  the whole chain (binding → `dispatch` → `navigate_message` → `select_navigated_message` →
  `bounds`) is exercised. The earlier three construct a `Selection` by hand and skip every link, so
  a dropped `bounds:` line or a rebind still passed.
- `crates/rally-tui/src/app/input.rs` — `select_navigated_message` passes `bounds`, with a comment
  on why the rect bounds the rows *between* the ends.
- `crates/rally-tui/src/app/copy_mode.rs`, `crates/rally-tui/src/app/catchup230_tests.rs` —
  `bounds: None` on the existing struct literals (compile-only; the field is new).

Tests run:

- `cargo test -p rally-tui --lib` — 0 failed.
- The new key-driven test was proven load-bearing: setting `bounds: None` in
  `select_navigated_message` (the pre-fix behaviour) makes both nav tests fail, with the rail
  columns highlighted; restoring it passes.
- Mouse behaviour pinned: a `selection_down(4, r.y)` / `selection_drag(4, r.y+2)` drag on a 120×30
  frame **with the rail visible** still asserts reverse-video at `x=0` and at `buf.area.right()-1`.

- Validated by the human in a real TUI: `alt+↑` / `alt+↓` message navigation behaves correctly.

## Next

- Optional, not yet agreed: a non-overflow HTTP `400` (an image-count rejection, for instance) must
  not be able to wedge a session. The cap in Phase 44 prevents the case we know of; this would be
  the general guard.
- Live testing of streaming and import against `scraping` (`host-1071b0fd`) is blocked until it gets
  a binary built elsewhere: no Rust toolchain there, glibc 2.39 against 2.44 here, no musl target
  and no zig.
