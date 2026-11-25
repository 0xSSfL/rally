# Phase 29 — Import chats from other coding apps (feat/ocd-replace)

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
